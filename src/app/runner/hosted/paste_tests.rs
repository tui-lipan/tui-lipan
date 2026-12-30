//! A paste that waits for the clipboard, as the app sees it: as one that does not.

use std::cell::RefCell;
use std::rc::Rc;

use super::HostedApp;
use super::tests::{Slow, ctrl, key, settle};
use crate::clipboard::{
    ClipboardConfig, ClipboardError, ClipboardProvider, PasteShiftInsertBehavior, PasteSource,
    RightClickAction,
};
use crate::core::event::MouseButton;
use crate::host::{HostEvent, HostPointer, HostPointerKind, HostProfile, PixelSize};
use crate::prelude::*;
use crate::widgets::{TextAreaPasteEvent, TextAreaVimMode};

type Log = Rc<RefCell<Vec<String>>>;
type View = fn(&Context<Logged>, &Log) -> Element;

/// Writes down all it is told, and reads the clipboard itself whenever a key comes by.
struct Logged {
    view: View,
    log: Log,
}

impl Component for Logged {
    type Message = String;
    type Properties = ();
    type State = String;

    fn create_state(&self, _: &()) -> String {
        "one two".into()
    }

    fn update(&mut self, text: String, ctx: &mut Context<Self>) -> Update {
        self.log.borrow_mut().push(format!("text {text}"));
        ctx.state = text;
        Update::full()
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        self.log
            .borrow_mut()
            .push(format!("bubbled {:?}", key.code));
        let _ = ctx.clipboard().read();
        KeyUpdate::unhandled(Update::none())
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        (self.view)(ctx, &self.log)
    }
}

fn log<T: 'static>(log: &Log, what: impl Fn(T) -> String + 'static) -> Callback<T> {
    let log = log.clone();
    Callback::new(move |event| log.borrow_mut().push(what(event)))
}

fn sees_keys(ctx: &Context<Logged>, log: &Log) -> KeyHandler {
    let (log, clipboard) = (log.clone(), ctx.clipboard());
    KeyHandler::new(move |key| {
        log.borrow_mut().push(format!("saw {:?}", key.code));
        let _ = clipboard.read();
        false
    })
}

fn input(ctx: &Context<Logged>, log: &Log) -> Element {
    Input::new(ctx.state.clone())
        .key_interceptor(sees_keys(ctx, log))
        .on_key(sees_keys(ctx, log))
        .on_change(
            ctx.link()
                .callback(|event: InputEvent| event.value.to_string()),
        )
        .into()
}

fn area(ctx: &Context<Logged>, to: &Log) -> TextArea {
    TextArea::new(ctx.state.clone())
        .key_interceptor(sees_keys(ctx, to))
        .on_key(sees_keys(ctx, to))
        .on_change(
            ctx.link()
                .callback(|event: TextAreaEvent| event.value.to_string()),
        )
}

fn pasted_area(ctx: &Context<Logged>, to: &Log) -> Element {
    area(ctx, to)
        .on_text_paste(log(to, |event: TextAreaPasteEvent| {
            format!("pasted {}", event.text)
        }))
        .into()
}

fn vim(ctx: &Context<Logged>, to: &Log) -> Element {
    area(ctx, to)
        .vim_motions(true)
        .on_vim_mode_change(log(to, |mode: TextAreaVimMode| format!("{mode:?}")))
        .into()
}

struct Now;

impl ClipboardProvider for Now {
    fn read_clipboard_text(&mut self) -> std::result::Result<String, ClipboardError> {
        Ok("[clip]".into())
    }

    fn write_clipboard_text(&mut self, _: &str) -> std::result::Result<(), ClipboardError> {
        Ok(())
    }

    fn read_primary_selection_text(&mut self) -> std::result::Result<String, ClipboardError> {
        Ok("[clip]".into())
    }

    fn supports_primary_selection(&self) -> bool {
        true
    }
}

fn app(view: View, events: &[HostEvent], at_once: bool) -> (HostedApp<Logged>, Log, Slow) {
    app_with(
        crate::TerminalKeyPolicy::FrameworkFirst,
        view,
        events,
        at_once,
    )
}

fn app_with(
    policy: crate::TerminalKeyPolicy,
    view: View,
    events: &[HostEvent],
    at_once: bool,
) -> (HostedApp<Logged>, Log, Slow) {
    let (log, slow) = (Log::default(), Slow::default());
    let mut app = App::new()
        .focus_policy(crate::FocusPolicy::Auto)
        .terminal_key_policy(policy)
        .clipboard_config(ClipboardConfig {
            enable_primary_selection: true,
            paste_shift_insert_behavior: PasteShiftInsertBehavior::PrimarySelection,
            middle_click_paste: PasteSource::PrimarySelection,
            right_click_action: RightClickAction::PasteClipboard,
            ..ClipboardConfig::default()
        });
    if at_once {
        app = app.clipboard_provider(Now);
    }
    let cell = PixelSize {
        width: 10,
        height: 20,
    };
    let root = Logged {
        view,
        log: log.clone(),
    };
    let profile = HostProfile::new(30, 4, cell);
    let mut app = HostedApp::new(app, root, (), profile, slow.clone()).expect("app");
    settle(&mut app);
    for event in events {
        app.dispatch(event.clone());
    }
    settle(&mut app);
    (app, log, slow)
}

/// What the app is told with a clipboard that answers later is what one is that answers at once.
#[track_caller]
fn same(view: View, events: &[HostEvent]) -> Vec<String> {
    same_with(crate::TerminalKeyPolicy::FrameworkFirst, view, events)
}

#[track_caller]
fn same_with(policy: crate::TerminalKeyPolicy, view: View, events: &[HostEvent]) -> Vec<String> {
    let (_, expected, _) = app_with(policy, view, events, true);
    let (mut app, seen, slow) = app_with(policy, view, events, false);
    while !slow.reads.borrow().is_empty() {
        slow.answer("[clip]");
        settle(&mut app);
    }
    let seen = seen.take();
    assert_eq!(seen, expected.take());
    seen
}

fn keys(keys: &str) -> Vec<HostEvent> {
    keys.chars().map(key).collect()
}

fn special(code: KeyCode, ctrl: bool) -> HostEvent {
    let held = KeyMods {
        ctrl,
        shift: true,
        ..KeyMods::NONE
    };
    HostEvent::Key(KeyEvent::new(code, held))
}

fn click(button: MouseButton) -> Vec<HostEvent> {
    [HostPointerKind::Down(button), HostPointerKind::Up(button)]
        .map(|kind| HostEvent::Pointer(HostPointer::new(kind, 2, 0)))
        .into()
}

#[test]
fn an_app_sees_a_late_paste_into_a_text_widget_once() {
    let seen = same(
        |ctx, log| {
            VStack::new()
                .child(Button::filled("Search"))
                .child(input(ctx, log).key("query"))
                .focus_group(FocusGroup::vertical().search_key("query"))
        },
        &[ctrl('v'), key('b')],
    );
    assert_eq!(seen.last().unwrap(), "text one two[clip]b");
    for view in [input, pasted_area] as [View; 2] {
        let seen = same(view, &[key('a'), ctrl('v'), key('b')]);
        let pasted = seen.iter().filter(|line| line.contains("[clip]"));
        assert!(pasted.count() > 0, "{seen:?}");
        same(view, &[ctrl('v'), ctrl('v'), key('b')]);
        same(view, &[special(KeyCode::Insert, false), key('b')]);
        for button in [MouseButton::Middle, MouseButton::Right] {
            let mut events = click(button);
            events.push(key('b'));
            assert!(
                same(view, &events)
                    .iter()
                    .any(|line| line.contains("[clip]"))
            );
        }
    }
}

#[test]
fn pastes_that_wait_together_all_come_in_order() {
    let mut events = click(MouseButton::Middle);
    events.extend(click(MouseButton::Middle));
    events.push(key('b'));
    let seen = same(input, &events);
    let pastes = seen.iter().filter(|line| line.starts_with("text"));
    assert!(
        seen.iter().any(|line| line.contains("[clip][clip]")),
        "{seen:?}"
    );
    assert_eq!(pastes.count(), 3, "{seen:?}");
}

#[test]
fn an_app_sees_a_late_vim_put_once() {
    for put in ["\"+p", "\"+P", "v\"+p", "V\"+p", "x\"+p.", "3\"+p", "\"+pu"] {
        let mut events = keys(put);
        events.extend(keys("iz"));
        let seen = same(vim, &events);
        assert!(
            seen.iter().any(|line| line.contains("[clip]")),
            "{put}: {seen:?}"
        );
    }
}

#[test]
fn an_app_that_reads_the_clipboard_itself_has_nothing_done_again() {
    fn button(ctx: &Context<Logged>, log: &Log) -> Element {
        Button::new("ok").on_key(sees_keys(ctx, log)).into()
    }
    for view in [button, input] as [View; 2] {
        let (_, seen, slow) = app(view, &keys("z"), false);
        assert!(slow.reads.borrow().is_empty(), "nothing is asked for");
        let saw = seen.take();
        assert_eq!(
            saw.iter().filter(|line| line.contains("saw")).count(),
            1,
            "{saw:?}"
        );
    }
}

#[cfg(feature = "terminal")]
mod pane {
    use super::*;
    use crate::widgets::{TerminalInputEvent, TerminalPasteEvent, TerminalPasteShortcutBehavior};

    fn bare(ctx: &Context<Logged>, to: &Log) -> Terminal {
        Terminal::new()
            .paste_shortcut_behavior(TerminalPasteShortcutBehavior::Performable)
            .on_key(sees_keys(ctx, to))
            .on_input(log(to, |input: TerminalInputEvent| {
                format!("{:?} {:?}", input.kind, input.bytes)
            }))
    }

    fn pane(ctx: &Context<Logged>, to: &Log) -> Element {
        bare(ctx, to).into()
    }

    fn pasting_pane(ctx: &Context<Logged>, to: &Log) -> Element {
        bare(ctx, to)
            .on_paste(log(to, |event: TerminalPasteEvent| {
                format!("{:?} {:?}", event.content, event.origin)
            }))
            .into()
    }

    const POLICIES: [crate::TerminalKeyPolicy; 3] = [
        crate::TerminalKeyPolicy::AppCommandsThenTerminal,
        crate::TerminalKeyPolicy::TerminalFirst,
        crate::TerminalKeyPolicy::TerminalOnly,
    ];

    #[test]
    fn an_app_sees_a_late_paste_into_a_pane_once() {
        let pastes = |seen: &[String]| seen.iter().filter(|line| is_paste(line)).count();
        for policy in POLICIES {
            for view in [pane, pasting_pane] as [View; 2] {
                let seen = same_with(policy, view, &[key('a'), ctrl('v'), key('b')]);
                assert_eq!(pastes(&seen), 1, "{policy:?} {seen:?}");
                let seen = same_with(policy, view, &[special(KeyCode::Char('V'), true), key('b')]);
                assert_eq!(pastes(&seen), 1, "{policy:?} {seen:?}");
                let mut events = click(MouseButton::Middle);
                events.push(key('b'));
                let seen = same_with(policy, view, &events);
                assert_eq!(pastes(&seen), 1, "{policy:?} {seen:?}");
            }
        }
        let empty = same(pasting_pane, &[HostEvent::Paste(String::new()), key('b')]);
        assert_eq!(pastes(&empty), 1, "{empty:?}");
        assert!(
            empty[0].contains(&format!("{:?}", crate::clipboard::PasteOrigin::Terminal)),
            "{empty:?}"
        );
    }

    fn is_paste(line: &str) -> bool {
        line.starts_with("Paste") || line.starts_with("Text(")
    }

    #[test]
    fn a_pane_gets_the_key_once_when_the_clipboard_has_no_text_for_it() {
        for policy in POLICIES {
            let events = [ctrl('v'), key('b')];
            let (mut app, seen, slow) = app_with(policy, pane, &events, false);
            assert!(seen.borrow().is_empty(), "{policy:?} {:?}", seen.borrow());
            for (_, reply) in slow.reads.take() {
                reply.answer(Ok(None));
            }
            settle(&mut app);
            let expected = ["Key [22]", "saw Char('v')", "Key [98]", "saw Char('b')"];
            assert_eq!(seen.take()[..expected.len()], expected, "{policy:?}");
        }
    }
}
