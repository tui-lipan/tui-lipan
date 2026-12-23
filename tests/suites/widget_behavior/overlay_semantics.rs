use tui_lipan::prelude::*;
use tui_lipan::{
    AutomationOptions, AutomationSession, AutomationStep, ItemDescription, Selector, SemanticNode,
    SemanticRole,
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
    let text = app.snapshot().frame.plain_text();
    assert!(text.contains("Saved just now"), "{text}");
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
                SearchItem::new("Open recent", 0),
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
        let first = active(&app).1;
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
