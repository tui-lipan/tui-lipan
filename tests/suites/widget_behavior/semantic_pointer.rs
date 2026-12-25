//! A selector works on a control exactly when the same event at its centre reaches it, whatever is
//! layered above it. Each operation is routed the way its own event is.
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use tui_lipan::core::event::MouseButton;
use tui_lipan::prelude::*;
use tui_lipan::{
    AutomationOptions, AutomationScrollDirection, AutomationSession, AutomationStep,
    ClipboardConfig, ClipboardError, ClipboardProvider, ContextMenu, DragPayload, FrameLabel,
    Selector, SemanticNode, SemanticRole,
};

type Log = Rc<RefCell<Vec<&'static str>>>;

struct Screen {
    view: Rc<dyn Fn(&Log) -> Element>,
    toast: Option<Toast>,
    log: Log,
}

impl Component for Screen {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _: &()) {}

    fn init(&mut self, ctx: &mut Context<Self>) -> Update {
        if let Some(toast) = self.toast.take() {
            ctx.toast().push(toast);
        }
        Update::full()
    }

    fn update(&mut self, (): (), _: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _: &Context<Self>) -> Element {
        (self.view)(&self.log)
    }
}

/// A callback that notes `what` happened.
fn say<T: 'static>(log: &Log, what: &'static str) -> Callback<T> {
    let log = Rc::clone(log);
    Callback::new(move |_| log.borrow_mut().push(what))
}

fn fill() -> Text {
    Text::new("").width(Length::Flex(1)).height(Length::Flex(1))
}

fn button(log: &Log, label: &'static str) -> Element {
    Button::new(label)
        .on_click(say(log, label))
        .automation_id(label)
}

/// The control under test, which notes that the event reached it.
fn control(log: &Log, operation: &str) -> Element {
    match operation {
        "click" => button(log, "reached"),
        "rclick" => MouseRegion::new()
            .on_click(say(log, "left"))
            .on_context_menu(say(log, "reached"))
            .child(fill())
            .into(),
        "hover" => MouseRegion::new()
            .on_hover_change(say(log, "reached"))
            .child(fill())
            .into(),
        "scroll" => {
            let rows = (0..40).map(|row| Element::from(Text::new(row.to_string())));
            ScrollView::new()
                .scroll_wheel(true)
                .on_scroll_to(say(log, "reached"))
                .children(rows)
                .into()
        }
        "drag" => {
            let log = Rc::clone(log);
            DragSource::new()
                .on_drag_start(move |_| {
                    log.borrow_mut().push("reached");
                    Some(Box::new(1_u32) as Box<dyn DragPayload>)
                })
                .child(fill())
                .into()
        }
        "drop" => DropTarget::new()
            .on_drop(say(log, "reached"))
            .child(fill())
            .into(),
        other => unreachable!("{other}"),
    }
}

/// What is layered over the control, in the same `ZStack`.
fn layer(log: &Log, name: &str) -> Option<Element> {
    let region = || MouseRegion::new().child(fill());
    Some(match name {
        "panel" | "see-through panel" => fill().into(),
        "clickable" => region().on_click(say(log, "layer")).into(),
        "disabled" => region().on_click(say(log, "layer")).disabled(true).into(),
        "hover effect" => region().on_hover_change(say(log, "layer")).into(),
        "motion" => region().on_mouse_move(say(log, "layer")).into(),
        "click through" => region().click_through(true).into(),
        "click through, drags" => region()
            .click_through(true)
            .drag_threshold(1, 1)
            .on_drag(say(log, "layer"))
            .into(),
        "click through, menu" => region()
            .click_through(true)
            .on_context_menu(say(log, "layer"))
            .into(),
        "wheel through" => region()
            .wheel_passthrough(true)
            .on_click(say(log, "layer"))
            .into(),
        _ => return None,
    })
}

/// An overlay somewhere else on the screen.
fn overlay(log: &Log, name: &str) -> Element {
    let popover = Popover::new()
        .trigger(button(log, "trigger"))
        .content(button(log, "inside"))
        .open(true);
    match name {
        "popover" => popover.on_close(say(log, "closed")).into(),
        "popover, no focus" => popover
            .on_close(say(log, "closed"))
            .capture_focus(false)
            .into(),
        "popover, no close" => popover.into(),
        "popover, passive" => popover.capture_focus(false).into(),
        "menu" => ContextMenu::new(button(log, "trigger"))
            .items(["a", "b"])
            .open(true)
            .on_close(say(log, "closed"))
            .into(),
        "modal" => Modal::new()
            .on_close(say(log, "closed"))
            .child(Text::new("Sure?"))
            .into(),
        _ => Spacer::new().height(Length::Px(1)).into(),
    }
}

fn screen(name: &'static str, operation: &'static str) -> (AutomationSession<Screen>, Log) {
    let view = move |log: &Log| {
        let see_through = matches!(
            name,
            "see-through panel" | "disabled" | "motion" | "hover effect" | "click through, drags"
        );
        let mut stack = ZStack::new()
            .passthrough(see_through)
            .child(control(log, operation).automation_id("target"));
        if let Some(layer) = layer(log, name) {
            stack = stack.child(layer);
        }
        let source = DragSource::new()
            .on_drag_start(|_| Some(Box::new(1_u32) as Box<dyn DragPayload>))
            .child(Text::new("source"));
        let target = Frame::new()
            .border(false)
            .width(Length::Px(20))
            .height(Length::Px(3))
            .child(stack);
        VStack::new()
            .child(overlay(log, name))
            .child(Spacer::new().height(Length::Flex(1)))
            .child(Element::from(source).automation_id("source"))
            .child(
                DropTarget::new()
                    .child(Text::new("aim"))
                    .automation_id("aim"),
            )
            .child(
                HStack::new()
                    .height(Length::Px(3))
                    .child(Spacer::new().width(Length::Flex(1)))
                    .child(target),
            )
            .into()
    };
    let toast = Toast::new("Saved the whole file")
        .duration(60.0)
        .min_width(Length::Px(20));
    let toast = match name {
        "toast" => Some(toast),
        "toast, stays" => Some(toast.dismiss_on_click(false)),
        "toast, action" => Some(toast.on_click(Callback::new(|()| ()))),
        _ => None,
    };
    session(Rc::new(view), toast)
}

fn session(
    view: Rc<dyn Fn(&Log) -> Element>,
    toast: Option<Toast>,
) -> (AutomationSession<Screen>, Log) {
    let slides_in = toast.is_some();
    let log = Log::default();
    let root = Screen {
        view,
        toast,
        log: Rc::clone(&log),
    };
    let options = AutomationOptions::default().viewport(40, 16);
    let mut app = AutomationSession::new(root, options).unwrap();
    if slides_in {
        app.execute(AutomationStep::advance(Duration::from_secs(1)))
            .unwrap();
    }
    log.borrow_mut().clear();
    (app, log)
}

fn target(app: &AutomationSession<Screen>, id: &str) -> SemanticNode {
    let tree = &app.snapshot().semantics;
    let has_id = |node: &&SemanticNode| {
        node.automation_id
            .as_ref()
            .is_some_and(|a| a.as_ref() == id)
    };
    tree.nodes().find(has_id).unwrap().clone()
}

fn centre(app: &AutomationSession<Screen>, id: &str) -> String {
    let bounds = target(app, id).clipped_bounds;
    let (x, y) = (
        bounds.x as u16 + bounds.w / 2,
        bounds.y as u16 + bounds.h / 2,
    );
    format!("cell:{x},{y}")
}

#[test]
fn a_selector_works_exactly_when_the_real_event_reaches_the_control() {
    let layers = [
        "nothing",
        "panel",
        "see-through panel",
        "clickable",
        "disabled",
        "hover effect",
        "motion",
        "click through",
        "click through, drags",
        "click through, menu",
        "wheel through",
        "popover",
        "popover, no focus",
        "popover, no close",
        "popover, passive",
        "menu",
        "modal",
        "toast",
        "toast, stays",
        "toast, action",
    ];
    let mut wrong = Vec::new();
    for operation in ["click", "rclick", "hover", "scroll", "drag", "drop"] {
        let mut outcomes = Vec::new();
        for name in layers {
            let (mut app, log) = screen(name, operation);
            let [on, source, aim] = ["target", "source", "aim"].map(|id| centre(&app, id));
            let script = match operation {
                "drag" => format!("drag:{on}>{aim}"),
                "drop" => format!("drag:{source}>{on}"),
                "scroll" => format!("hover:{on};scroll:down"),
                _ => format!("{operation}:{on}"),
            };
            app.execute_script(&script).unwrap();
            let real = log.borrow().contains(&"reached");

            let (mut app, log) = screen(name, operation);
            let [on, source, aim] = ["target", "source", "aim"].map(Selector::id);
            let down = AutomationScrollDirection::Down;
            let step = match operation {
                "click" => AutomationStep::click(on),
                "rclick" => AutomationStep::click_button(on, MouseButton::Right),
                "hover" => AutomationStep::hover(on),
                "scroll" => AutomationStep::scroll(Some(on), down),
                "drag" => AutomationStep::drag(on, aim),
                _ => AutomationStep::drag(source, on),
            };
            let result = app.execute(step).map(|_| ());
            let selected = log.borrow().contains(&"reached");
            if (result.is_ok(), selected) != (real, real) {
                wrong.push(format!("{operation}, {name}: {real} {selected} {result:?}"));
            }
            outcomes.push(real);
        }
        assert!(outcomes.contains(&true) && outcomes.contains(&false));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A group with a role takes the focus of its first control, which has nothing to do with where the
/// pointer goes.
#[test]
fn a_group_is_not_covered_by_the_controls_in_it() {
    let session = || {
        let view = |log: &Log| {
            let button = |label| {
                Button::new(label)
                    .width(Length::Flex(1))
                    .on_click(say(log, label))
            };
            let tools = ["first", "second", "third"].map(|label| Element::from(button(label)));
            let tools = Element::from(
                HStack::new()
                    .width(Length::Px(30))
                    .height(Length::Px(1))
                    .children(tools),
            );
            let region = MouseRegion::new()
                .on_hover_change(say(log, "hovered"))
                .on_context_menu(say(log, "menu"))
                .child(
                    tools
                        .semantic_role(SemanticRole::Toolbar)
                        .automation_id("bar"),
                );
            VStack::new().child(region).into()
        };
        session(Rc::new(view), None)
    };
    let (mut app, log) = session();
    let bar = target(&app, "bar");
    assert_eq!((bar.covered, bar.actionable), (false, true));
    // The centre lies on another control than the one that takes the focus.
    let on = centre(&app, "bar");
    app.execute_script(&format!("click:{on}")).unwrap();
    assert_eq!(log.borrow().last(), Some(&"second"));

    let bar = || Selector::id("bar");
    for (step, script, event) in [
        (AutomationStep::hover(bar()), "hover", "hovered"),
        (
            AutomationStep::click_button(bar(), MouseButton::Right),
            "rclick",
            "menu",
        ),
    ] {
        let (mut app, log) = session();
        app.execute(step).unwrap();
        assert!(log.borrow().contains(&event));
        let selected = log.take();
        let (mut app, log) = session();
        let on = centre(&app, "bar");
        app.execute_script(&format!("{script}:{on}")).unwrap();
        assert_eq!(selected, *log.borrow());
    }
}

struct Copies(Log);

impl ClipboardProvider for Copies {
    fn read_clipboard_text(&mut self) -> std::result::Result<String, ClipboardError> {
        Ok(String::new())
    }

    fn write_clipboard_text(&mut self, _: &str) -> std::result::Result<(), ClipboardError> {
        self.0.borrow_mut().push("copied");
        Ok(())
    }
}

/// A right click copies a toast before any widget sees it.
#[test]
fn a_right_click_by_selector_copies_a_toast_that_allows_it() {
    for copyable in [true, false] {
        for clickable in [true, false] {
            for dismiss in [true, false] {
                let session = || {
                    let toast = Toast::new("Saved the whole file").duration(60.0);
                    let toast = toast.copyable(copyable).dismiss_on_click(dismiss);
                    let toast = if clickable {
                        toast.on_click(Callback::new(|()| ()))
                    } else {
                        toast
                    };
                    let view = |log: &Log| {
                        let region = MouseRegion::new().on_context_menu(say(log, "menu"));
                        Element::from(region.child(fill())).automation_id("under")
                    };
                    let log = Log::default();
                    let root = Screen {
                        view: Rc::new(view),
                        toast: Some(toast),
                        log: Rc::clone(&log),
                    };
                    let app = App::new().clipboard_provider(Copies(Rc::clone(&log)));
                    let app = app.clipboard_config(ClipboardConfig {
                        enable_osc52: false,
                        ..ClipboardConfig::default()
                    });
                    // The toast fills the screen, so it lies over the centre of the control.
                    let options = AutomationOptions::default().viewport(26, 6);
                    let mut app = AutomationSession::with_app(app, root, (), options).unwrap();
                    app.execute(AutomationStep::advance(Duration::from_secs(1)))
                        .unwrap();
                    (app, log)
                };
                let case = (copyable, clickable, dismiss);
                let copied: &[&str] = if copyable { &["copied"] } else { &[] };

                let (mut app, log) = session();
                let alert = Selector::role(SemanticRole::Alert);
                let click = AutomationStep::click_button(alert, MouseButton::Right);
                assert_eq!(app.execute(click).is_ok(), copyable, "{case:?}");
                assert_eq!(*log.borrow(), copied, "{case:?}");

                // The real click under the toast does the same, so the control there is refused.
                let (mut app, log) = session();
                let on = centre(&app, "under");
                app.execute_script(&format!("rclick:{on}")).unwrap();
                let real = log.take();
                if copyable {
                    assert_eq!(real, copied, "{case:?}");
                }
                let (mut app, log) = session();
                let under = AutomationStep::click_button(Selector::id("under"), MouseButton::Right);
                let reached = real.contains(&"menu");
                assert_eq!(app.execute(under).is_ok(), reached, "{case:?}");
                assert_eq!(log.borrow().contains(&"menu"), reached, "{case:?}");
            }
        }
    }
}

/// Layouts around a popup. What a callback notes says what its control is for: `open` opens the
/// popup, `inner` lies inside the control that does, anything else has a use of its own.
const POPUPS: [&str; 27] = [
    "button",
    "no focus",
    "no close",
    "local",
    "disabled",
    "wrapped",
    "toolbar",
    "toolbar, button first",
    "card",
    "row",
    "label beside",
    "list around",
    "badge",
    "checkbox",
    "input",
    "region",
    "region, small button",
    "region around",
    "menu region around",
    "frame title",
    "menu",
    "menu on region",
    "menu on section",
    "nested",
    "toast",
    "select",
    "combo box",
];

fn popup(log: &Log, name: &str, open: bool) -> Element {
    let named = |label: &'static str, id: &'static str| {
        Button::new(id).on_click(say(log, label)).automation_id(id)
    };
    let popover = |trigger: Element| {
        Popover::new()
            .trigger(trigger)
            .content(named("inside", "inside"))
            .open(open)
            .on_close(say(log, "closed"))
    };
    let id = |element: Element, id: &'static str| element.automation_id(id);
    let menu = |trigger: Element| {
        let menu = ContextMenu::new(trigger).items(["a", "b"]).open(open);
        id(menu.on_close(say(log, "closed")).into(), "popup")
    };
    let trigger = || named("open", "trigger");
    let toggles = || {
        let log = Rc::clone(log);
        Callback::new(move |open| log.borrow_mut().push(if open { "open" } else { "closed" }))
    };
    let plain = || id(popover(trigger()).into(), "popup");
    let region = || MouseRegion::new().on_click(say(log, "open"));
    match name {
        "no focus" => id(popover(trigger()).capture_focus(false).into(), "popup"),
        "no close" => {
            let popover = Popover::new().trigger(trigger()).content(Text::new("x"));
            id(popover.open(open).into(), "popup")
        }
        "local" => id(
            popover(trigger()).scope(OverlayScope::Local).into(),
            "popup",
        ),
        "disabled" => {
            let button = Button::new("Off").disabled(true).on_click(say(log, "open"));
            id(popover(button.automation_id("trigger")).into(), "popup")
        }
        "wrapped" => {
            let source = DragSource::new()
                .on_drag_start(|_| Some(Box::new(1_u32) as Box<dyn DragPayload>))
                .child(plain());
            let frame = Frame::new().height(Length::Px(3)).width(Length::Px(20));
            id(frame.child(id(source.into(), "source")).into(), "frame")
        }
        "toolbar" => {
            let row = HStack::new().child(plain());
            let row = Element::from(row.child(named("other", "short")));
            id(row.semantic_role(SemanticRole::Toolbar), "bar")
        }
        "toolbar, button first" => {
            let row = HStack::new().child(named("other", "a"));
            let row = Element::from(row.child(plain()));
            id(row.semantic_role(SemanticRole::Toolbar), "bar")
        }
        "card" => {
            let row = HStack::new().child(Text::new("Ab")).child(plain());
            let card = MouseRegion::new().on_click(say(log, "card"));
            id(card.child(row.child(Text::new("Cd"))).into(), "card")
        }
        "row" => {
            let row = HStack::new()
                .child(named("first", "first"))
                .child(named("second", "second"));
            id(popover(id(row.into(), "row")).into(), "popup")
        }
        "label beside" => {
            let row = HStack::new().child(Text::new("Sort by ")).child(trigger());
            id(popover(id(row.into(), "row")).into(), "popup")
        }
        "list around" => {
            let input = Input::new("")
                .width(Length::Px(9))
                .on_focus(say(log, "focused"));
            let popover = id(popover(input.into()).capture_focus(false).into(), "popup");
            let list = ScrollView::new().scroll_wheel(true).height(Length::Px(4));
            id(list.child(popover).into(), "list")
        }
        "badge" => {
            let stack = ZStack::new()
                .child(Button::filled("a wide button").on_click(say(log, "under")))
                .child(named("badge", "on-top-of-it-all"));
            id(popover(id(stack.into(), "stack")).into(), "popup")
        }
        "checkbox" => {
            let checkbox = Checkbox::new(false)
                .label("More")
                .on_toggle(say(log, "toggled"));
            id(popover(checkbox.automation_id("trigger")).into(), "popup")
        }
        "input" => {
            let input = Input::new("").on_focus(say(log, "focused"));
            let popover = popover(input.automation_id("trigger")).capture_focus(false);
            id(popover.into(), "popup")
        }
        "region" => {
            let region = region().child(named("inner", "inner"));
            id(popover(id(region.into(), "trigger")).into(), "popup")
        }
        "region, small button" => {
            let row = HStack::new().child(named("inner", "in"));
            let row = row.child(Text::new("a longer label beside it"));
            let region = region().child(id(row.into(), "row"));
            id(popover(id(region.into(), "trigger")).into(), "popup")
        }
        "region around" => {
            let popover = popover(id(Text::new("Label").into(), "label"));
            id(region().child(id(popover.into(), "popup")).into(), "region")
        }
        "menu region around" => {
            let region = MouseRegion::new().on_context_menu(say(log, "open"));
            id(
                region.child(menu(named("inner", "trigger"))).into(),
                "region",
            )
        }
        "frame title" => {
            let title = FrameLabel::new("Options").on_click(say(log, "open"));
            let frame = Frame::new().height(Length::Px(1)).title(title);
            id(popover(id(frame.into(), "trigger")).into(), "popup")
        }
        "menu" => menu(named("inner", "trigger")),
        "menu on region" => {
            let rows = VStack::new()
                .child(named("one", "one"))
                .child(named("two", "two"))
                .child(named("three", "three"));
            let region = MouseRegion::new().on_context_menu(say(log, "open"));
            menu(id(region.child(id(rows.into(), "rows")).into(), "region"))
        }
        "menu on section" => {
            let section = AccordionItem::new("Section", named("row", "row"));
            let accordion = Accordion::new()
                .item(section)
                .on_toggle(say(log, "toggled"));
            menu(id(accordion.into(), "section"))
        }
        "nested" => {
            let inner = Popover::new()
                .trigger(named("open 2", "trigger-2"))
                .content(named("inside-2", "inside-2"))
                .open(open)
                .on_close(say(log, "closed 2"));
            let content = VStack::new()
                .child(named("beside-2", "beside-2"))
                .child(id(inner.into(), "popup-2"));
            let outer = popover(trigger()).content(content).open(true);
            id(outer.into(), "popup")
        }
        "select" => {
            let select = Select::new().options(["One", "Two"]).placeholder("Pick");
            let select = select.expanded(open).on_toggle(toggles());
            id(select.width(Length::Px(20)).into(), "select")
        }
        "combo box" => {
            let combo = ComboBox::new().choices([Choice::new("a", "Paris")]);
            let combo = combo.open(open).on_open_change(toggles());
            id(combo.into(), "combo")
        }
        _ => plain(),
    }
}

/// The app with the popup closed or open, next to controls that have nothing to do with it.
fn around_popup(name: &'static str, open: bool) -> (AutomationSession<Screen>, Log) {
    let view = move |log: &Log| {
        let other = MouseRegion::new()
            .on_context_menu(say(log, "menu"))
            .child(button(log, "other"));
        let gap = || Spacer::new().width(Length::Flex(1));
        let rest = Spacer::new().height(Length::Flex(1));
        let other = Element::from(other).automation_id("others");
        let popup = HStack::new();
        let column = VStack::new();
        let column = if name == "toast" {
            // Toasts are in the bottom right corner.
            let popup = popup.child(gap()).child(self::popup(log, name, open));
            let popup = popup.height(Length::Px(3));
            column.child(other).child(rest).child(popup)
        } else {
            let popup = popup.child(self::popup(log, name, open)).child(gap());
            column.child(popup).child(rest).child(other)
        };
        Element::from(column).automation_id("column")
    };
    let toast = Toast::new("Saved the whole file").duration(60.0);
    let toast = (name == "toast" && open).then_some(toast);
    session(Rc::new(view), toast)
}

/// Send one click and return whether it was accepted and what it did.
fn outcome(
    name: &'static str,
    open: bool,
    click: impl FnOnce(&mut AutomationSession<Screen>) -> bool,
) -> (bool, Vec<&'static str>) {
    let (mut app, log) = around_popup(name, open);
    let accepted = click(&mut app);
    (accepted, log.take())
}

/// What a click on a control does while the popup is closed is what the control is for. While the
/// popup is open, a selector may click it exactly when the real click still does that, or closes
/// the popup that the control opens.
#[test]
fn a_selector_clicks_exactly_what_the_real_click_does_around_a_popup() {
    let opens = |did: &[&str], suffix: &str| {
        let opens =
            |what: &&str| *what == format!("open{suffix}") || *what == format!("inner{suffix}");
        did.iter().any(opens)
    };
    let mut wrong = Vec::new();
    let mut seen = [0; 3];
    for name in POPUPS {
        let ids = |open| -> Vec<String> {
            let (app, _) = around_popup(name, open);
            let nodes = app.snapshot().semantics.nodes().filter(|node| node.in_view);
            let ids = nodes.filter_map(|node| node.automation_id.as_ref());
            ids.map(|id| id.as_ref().to_owned()).collect()
        };
        let closed = ids(false);
        for id in &ids(true) {
            for button in [MouseButton::Left, MouseButton::Right] {
                let verb = if button == MouseButton::Left {
                    "click"
                } else {
                    "rclick"
                };
                let real = |open, verb: &str| {
                    outcome(name, open, |app| {
                        let on = centre(app, id);
                        app.execute_script(&format!("{verb}:{on}")).is_ok()
                    })
                    .1
                };
                let selected = |open| {
                    outcome(name, open, |app| {
                        let step = AutomationStep::click_button(Selector::id(id.clone()), button);
                        app.execute(step).is_ok()
                    })
                };
                let now = real(true, verb);
                let (accepted, did) = selected(true);
                if button == MouseButton::Right && now.is_empty() {
                    // Nothing says whether it arrived.
                    continue;
                }
                let keeps = if closed.contains(id) {
                    let (offered, meant) = selected(false);
                    let before = real(false, verb);
                    // A node lists its left click, and a group leaves the ones in it out.
                    let listed = button == MouseButton::Left
                        || before.is_empty()
                        || before[0].starts_with("closed");
                    if !offered && !listed || offered && meant != before {
                        wrong.push(format!("{name}, closed, {verb} {id}: {before:?} {meant:?}"));
                    }
                    let left = real(false, "click");
                    let closes = |suffix: &str| {
                        now == [format!("closed{suffix}")]
                            && (opens(&before, suffix) || opens(&left, suffix))
                    };
                    offered && (!before.is_empty() && now == before || closes("") || closes(" 2"))
                } else {
                    !now.is_empty() && !now[0].starts_with("closed")
                };
                seen[if !keeps {
                    0
                } else if now[0].starts_with("closed") {
                    1
                } else {
                    2
                }] += 1;
                if accepted != keeps || accepted && did != now {
                    wrong.push(format!(
                        "{name}, {verb} {id}: real {now:?}, selector {accepted} {did:?}"
                    ));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{seen:?}\n{}", wrong.join("\n"));
    assert!(seen.iter().all(|count| *count > 10), "{seen:?}");
}
