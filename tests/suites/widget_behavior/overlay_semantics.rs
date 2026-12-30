use tui_lipan::prelude::*;
use tui_lipan::{
    AutomationOptions, AutomationSession, AutomationStep, FrameLabel, ItemDescription,
    OverlayScope, Selector, SemanticNode, SemanticRole,
};

struct Toolbar;

#[derive(Default)]
struct Shown {
    filters: bool,
    saved: bool,
}

struct Badge;

impl Component for Badge {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _: &()) {}

    fn update(&mut self, (): (), _: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _: &Context<Self>) -> Element {
        Text::new("passed").into()
    }
}

impl Component for Toolbar {
    type Message = bool;
    type Properties = ();
    type State = Shown;

    fn create_state(&self, _: &()) -> Shown {
        Shown::default()
    }

    fn update(&mut self, filters: bool, ctx: &mut Context<Self>) -> Update {
        if filters {
            ctx.state.filters = !ctx.state.filters;
        } else {
            ctx.state.saved = true;
        }
        Update::render()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let hint = if ctx.state.saved {
            "Saved just now"
        } else {
            "Write changes to disk"
        };
        let card = VStack::new()
            .child(Text::new("Build  7"))
            .child(tui_lipan::child(|| Badge, ()))
            .child(Element::from(Text::new("decoration")).semantic_hidden());
        let secret = Text::new("hunter2").sensitive_value(true);
        VStack::new()
            .child(
                Tooltip::new(hint).child(
                    Button::new("Save")
                        .on_click(ctx.link().callback(|_| false))
                        .automation_id("save"),
                ),
            )
            .child(
                Tooltip::new(card).child(Frame::new().child(Text::new("#7").automation_id("card"))),
            )
            .child(
                Tooltip::new("Opens the run").child(
                    HStack::new()
                        .child(Text::new("Run"))
                        .child(
                            Tooltip::new("Stops it").child(Button::new("x").automation_id("stop")),
                        )
                        .automation_id("row"),
                ),
            )
            .child(Tooltip::new(secret).child(Text::new("****").automation_id("secret")))
            .child(
                Popover::new()
                    .trigger(
                        Button::new("Filters")
                            .on_click(ctx.link().callback(|_| true))
                            .automation_id("filters"),
                    )
                    .content(Button::new("Reset").automation_id("reset"))
                    .open(ctx.state.filters)
                    .on_close(ctx.link().callback(|()| true)),
            )
            .into()
    }
}

fn session<C: Component<Properties = ()>>(root: C) -> AutomationSession<C> {
    AutomationSession::new(root, AutomationOptions::default().viewport(40, 16)).unwrap()
}

fn node<'a, C: Component>(app: &'a AutomationSession<C>, id: &str) -> &'a SemanticNode {
    let mut nodes = app.snapshot().semantics.nodes();
    nodes
        .find(|n| n.automation_id.as_ref().is_some_and(|a| a.as_ref() == id))
        .unwrap()
}

#[test]
fn a_tooltip_describes_the_control_it_covers_while_closed_and_open() {
    let mut app = session(Toolbar);
    let help = |app: &AutomationSession<Toolbar>, id: &str| node(app, id).description.clone();

    assert_eq!(help(&app, "save").as_deref(), Some("Write changes to disk"));
    assert_eq!(help(&app, "card").as_deref(), Some("Build 7 passed"));
    // The outer tooltip belongs to the row, not to the button that has its own.
    assert_eq!(help(&app, "row").as_deref(), Some("Opens the run"));
    assert_eq!(help(&app, "stop").as_deref(), Some("Stops it"));
    assert_eq!(help(&app, "secret"), None);

    app.execute(AutomationStep::click(Selector::id("save")))
        .unwrap();
    let save = node(&app, "save");
    assert!(save.focused);
    assert_eq!(save.description.as_deref(), Some("Saved just now"));
    assert_eq!(save.expanded, None);
    // The press hides the popup, but the control keeps the updated description.
    let text = app.snapshot().frame.plain_text();
    assert!(!text.contains("Saved just now"), "{text}");
    app.execute_script("key:x").unwrap();
    let text = app.snapshot().frame.plain_text();
    assert!(text.contains("Saved just now"), "{text}");
    assert_eq!(help(&app, "save").as_deref(), Some("Saved just now"));
}

#[test]
fn a_popover_trigger_reports_whether_its_content_is_open() {
    let mut app = session(Toolbar);
    assert_eq!(node(&app, "filters").expanded, Some(false));

    app.execute(AutomationStep::click(Selector::id("filters")))
        .unwrap();
    assert_eq!(node(&app, "filters").expanded, Some(true));
    assert!(node(&app, "reset").focused);

    app.execute_script("key:esc").unwrap();
    assert_eq!(node(&app, "filters").expanded, Some(false));
    assert!(node(&app, "filters").focused);
}

/// The first node with a role in a view that never changes.
fn only(role: SemanticRole, view: impl Into<Element>) -> SemanticNode {
    let view = view.into();
    let app = session(tui_lipan::Mockup::new(move || view.clone()));
    let mut nodes = app.snapshot().semantics.nodes();
    nodes.find(|n| n.role == role).unwrap().clone()
}

#[test]
fn a_tooltip_says_nothing_when_anything_around_it_is_sensitive() {
    let button = || Element::from(Button::new("Show"));
    let tip = |child: Element| Element::from(Tooltip::new("sk-123").child(child));
    let framed = Element::from(Frame::new().child(button()));
    for view in [
        tip(button()).sensitive_value(true),
        tip(framed.sensitive_value(true)),
        Element::from(VStack::new().child(tip(button()))).sensitive_value(true),
    ] {
        assert_eq!(only(SemanticRole::Button, view).description, None);
    }
    let hidden = tip(button().semantic_hidden());
    let app = session(tui_lipan::Mockup::new(move || hidden.clone()));
    let mut nodes = app.snapshot().semantics.nodes();
    assert!(nodes.all(|n| n.description.is_none()));
}

#[test]
fn a_tooltip_combines_with_a_field_and_an_open_popover() {
    let field = Field::new("Email")
        .error(Some("Required"))
        .child(Tooltip::new("We never spam").child(Input::new("a")));
    let input = only(SemanticRole::TextBox, field);
    assert_eq!(input.name.as_deref(), Some("Email"));
    assert_eq!(
        input.description.as_deref(),
        Some("Required. We never spam")
    );
    assert!(input.invalid);

    for open in [false, true] {
        let popover = Popover::new()
            .scope(OverlayScope::Local)
            .trigger(Button::new("Filters").on_click(Callback::new(|_| {})))
            .content(Text::new("Reset"))
            .open(open);
        let tip = Tooltip::new("Filter items").child(popover);
        let button = only(SemanticRole::Button, tip);
        assert_eq!(button.description.as_deref(), Some("Filter items"));
        assert_eq!(button.expanded, Some(open));
    }

    let long = Tooltip::new("语".repeat(5000)).child(Button::new("Help"));
    let text = only(SemanticRole::Button, long).description.unwrap();
    assert!(text.len() < 2010 && text.ends_with('…'));
}

#[test]
fn only_a_control_that_opens_the_popup_reports_expanded() {
    let menu = |trigger: Element| ContextMenu::new(trigger).items([ListItem::new("Cut")]);
    let editor = menu(TextArea::new("hello").into());
    assert_eq!(only(SemanticRole::TextArea, editor).expanded, None);
    let list = menu(List::new().items([ListItem::new("a")]).into());
    assert_eq!(only(SemanticRole::List, list).expanded, None);
    let button = menu(Button::new("Options").disabled(true).into());
    assert_eq!(only(SemanticRole::Button, button).expanded, Some(false));
}

#[test]
fn a_clickable_area_that_opens_a_popover_reports_expanded_on_itself() {
    let click = || Callback::new(|_| ());
    let title = FrameLabel::new("Menu").on_click(Callback::new(|_| ()));
    let frame = Frame::new().title(title).child(Text::new("Body"));
    let region = MouseRegion::new()
        .on_click(click())
        .child(Text::new("Body"));
    let drag = MouseRegion::new()
        .on_drag(Callback::new(|_| ()))
        .child(Text::new("Body"));
    for (what, trigger, expanded) in [
        ("clickable title", Element::from(frame), Some(false)),
        ("clickable region", region.into(), Some(false)),
        ("drag handle", drag.into(), None),
    ] {
        let popover = Popover::new()
            .trigger(trigger.automation_id("trigger"))
            .content(Text::new("Options"))
            .open(false);
        let app = session(tui_lipan::Mockup::new(move || popover.clone().into()));
        assert_eq!(node(&app, "trigger").expanded, expanded, "{what}");
    }
}

struct Palettes {
    commands: bool,
}

impl Component for Palettes {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _: &()) {}

    fn init(&mut self, ctx: &mut Context<Self>) -> Update {
        for (id, label) in [("open", "Open recent"), ("wrap", "Wrap long lines")] {
            ctx.register_command(
                CommandEntry::builder(id)
                    .label(label)
                    .description("Applies to the current editor only")
                    .build(),
            );
        }
        Update::none()
    }

    fn update(&mut self, (): (), _: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _: &Context<Self>) -> Element {
        if self.commands {
            return CommandPalette::new().width(Length::Px(30)).into();
        }
        let details = ItemDescription::new()
            .left("Applies to the current editor only")
            .right("Ctrl+K");
        SearchPalette::new()
            .items(vec![
                SearchItem::new("Open recent", 0)
                    .description(ItemDescription::new().left(" ").right("Ctrl+O")),
                SearchItem::new("Wrap long lines", 1).description(details),
            ])
            .max_width(Length::Px(30))
            .into()
    }
}

/// The focused node's role and the active result's name and details.
fn active<C: Component>(app: &AutomationSession<C>) -> (SemanticRole, String, String) {
    let tree = &app.snapshot().semantics;
    let focused = tree.nodes().find(|n| n.focused).unwrap().role;
    let results = tree
        .nodes()
        .find(|n| n.role == SemanticRole::List && n.name.as_deref() == Some("Results"))
        .unwrap();
    let mut rows = results.children.iter().filter(|n| n.selected == Some(true));
    let row = rows.next().unwrap();
    assert!(rows.next().is_none());
    (
        focused,
        row.name.clone().unwrap(),
        row.description.clone().unwrap_or_default(),
    )
}

#[test]
fn palettes_name_the_active_result_in_full_while_the_query_keeps_focus() {
    for (commands, details) in [
        (false, "Applies to the current editor only, Ctrl+K"),
        (true, "Applies to the current editor only"),
    ] {
        let mut app = session(Palettes { commands });
        if !commands {
            // The modal around the command palette focuses its query itself.
            app.execute_script("key:tab").unwrap();
        }
        let (_, first, first_details) = active(&app);
        if !commands {
            assert_eq!(first_details, "Ctrl+O");
        }
        app.execute_script("key:down").unwrap();
        assert_ne!(active(&app).1, first);
        app.execute_script("type:lines").unwrap();
        let wrap = (
            SemanticRole::TextBox,
            "Wrap long lines".to_owned(),
            details.to_owned(),
        );
        assert_eq!(active(&app), wrap);
    }
}
