//! A selector works on a control exactly when the same event at its centre reaches it, whatever is
//! layered above it. Each operation is routed the way its own event is.
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use tui_lipan::core::event::MouseButton;
use tui_lipan::prelude::*;
use tui_lipan::{
    AutomationOptions, AutomationScrollDirection, AutomationSession, AutomationStep, ContextMenu,
    DragPayload, Selector, SemanticNode,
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
        "popover, row" => popover
            .trigger(
                HStack::new()
                    .child(button(log, "trigger"))
                    .child(button(log, "second")),
            )
            .on_close(say(log, "closed"))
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
    let log = Log::default();
    let root = Screen {
        view: Rc::new(view),
        toast,
        log: Rc::clone(&log),
    };
    let options = AutomationOptions::default().viewport(40, 16);
    let mut app = AutomationSession::new(root, options).unwrap();
    // Toasts slide in.
    app.execute(AutomationStep::advance(Duration::from_secs(1)))
        .unwrap();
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

#[test]
fn only_a_click_on_the_control_that_opened_a_popup_still_closes_it() {
    for (name, closes) in [
        ("popover", true),
        ("popover, no focus", true),
        ("menu", true),
        // Neither button in the row stands for the popover, and nothing closes the last one.
        ("popover, row", false),
        ("popover, no close", false),
    ] {
        let (mut app, log) = screen(name, "click");
        assert!(target(&app, "target").covered, "{name}");
        let trigger = target(&app, "trigger");
        let shown = (trigger.covered, trigger.actionable);
        assert_eq!(shown, (!closes, closes), "{name}: {trigger:#?}");
        let result = app.execute(AutomationStep::click(Selector::id("trigger")));
        assert_eq!(result.is_ok(), closes, "{name}");
        let expected: &[&str] = if closes { &["closed"] } else { &[] };
        assert_eq!(*log.borrow(), expected, "{name}");
    }
}
