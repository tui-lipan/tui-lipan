//! What a semantic snapshot promises about a node is what a real click, key or focus step does.
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use tui_lipan::prelude::*;
use tui_lipan::{
    Animated, AutomationError, AutomationOptions, AutomationScrollDirection, AutomationSession,
    AutomationStep, Badge, CapStyle, DragPayload, ExitAnimation, FrameLabel, KeyCapture, PanView,
    Selector, SemanticAction, SemanticNode, SemanticRole, TabEdge, VisibilityAnimation,
};

type Outcome<T> = std::result::Result<T, AutomationError>;
type Log = Rc<RefCell<Vec<String>>>;

/// `view`, drawn again after every report with the reports so far.
struct Screen<F> {
    view: F,
    log: Log,
}

impl<F: Fn(&[String], &Callback<String>) -> Element + 'static> Component for Screen<F> {
    type Message = String;
    type Properties = ();
    type State = ();

    fn create_state(&self, _: &()) {}

    fn update(&mut self, entry: String, _: &mut Context<Self>) -> Update {
        self.log.borrow_mut().push(entry);
        Update::full()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        (self.view)(&self.log.borrow(), &ctx.link().callback(|entry| entry))
    }
}

struct Shown<F: Fn(&[String], &Callback<String>) -> Element + 'static> {
    app: AutomationSession<Screen<F>>,
    log: Log,
}

fn show<F: Fn(&[String], &Callback<String>) -> Element + 'static>(view: F) -> Shown<F> {
    let log = Log::default();
    let screen = Screen {
        view,
        log: log.clone(),
    };
    let options = AutomationOptions::default().viewport(40, 14);
    Shown {
        app: AutomationSession::new(screen, options).unwrap(),
        log,
    }
}

impl<F: Fn(&[String], &Callback<String>) -> Element + 'static> Shown<F> {
    fn run(&mut self, step: AutomationStep) -> Outcome<Vec<String>> {
        let seen = self.log.borrow().len();
        self.app.execute(step)?;
        Ok(self.log.borrow()[seen..].to_vec())
    }

    fn click(&mut self, id: &'static str) -> Outcome<Vec<String>> {
        self.run(AutomationStep::click(Selector::id(id)))
    }

    fn click_cell(&mut self, x: u16, y: u16) -> Vec<String> {
        let seen = self.log.borrow().len();
        let script = format!("click:cell:{x},{y}");
        self.app.execute_script(&script).unwrap();
        self.log.borrow()[seen..].to_vec()
    }

    fn press(&mut self, code: KeyCode) -> Vec<String> {
        self.run(AutomationStep::key(KeyEvent::new(code, KeyMods::NONE)))
            .unwrap()
    }

    fn find(&self, matches: impl Fn(&SemanticNode) -> bool) -> Option<SemanticNode> {
        let tree = &self.app.snapshot().semantics;
        tree.nodes().find(|node| matches(node)).cloned()
    }

    fn id(&self, id: &str) -> SemanticNode {
        self.find(|node| {
            node.automation_id
                .as_ref()
                .is_some_and(|a| a.as_ref() == id)
        })
        .unwrap_or_else(|| panic!("no #{id} in {:#?}", self.app.snapshot().semantics))
    }
}

fn button(label: &'static str, report: &Callback<String>) -> Element {
    let report = report.clone();
    Button::new(label)
        .on_click(Callback::new(move |_| report.emit(label.to_owned())))
        .automation_id(label)
}

fn refused<T: std::fmt::Debug>(result: Outcome<T>) -> bool {
    matches!(result, Err(AutomationError::NotActionable))
}

#[test]
fn a_covered_control_is_marked_and_never_clicks_what_covers_it() {
    for (what, layer, covers) in [
        ("control", 0, true),
        ("plain panel", 1, true),
        ("see-through panel", 2, false),
        ("click-through panel", 3, false),
        ("click-through drag handle", 4, false),
    ] {
        let mut app = show(move |_, report| {
            let top = match layer {
                0 => button("Cover", report),
                3 => MouseRegion::new().click_through(true).into(),
                4 => MouseRegion::new()
                    .on_drag(Callback::new(|_| ()))
                    .click_through(true)
                    .into(),
                _ => Text::new("Notice").into(),
            };
            let layers = ZStack::new()
                .passthrough(layer == 2)
                .child(button("Under", report))
                .child(top);
            VStack::new()
                .child(layers.max_height(Length::Px(1)))
                .child(button("Beside", report))
                .into()
        });
        let node = app.id("Under");
        assert_eq!(
            (node.covered, node.actionable, node.in_view),
            (covers, !covers, true),
            "{what}: {node:#?}"
        );
        assert!(node.actions.contains(&SemanticAction::Click), "{what}");
        let clicked = app.click("Under");
        if covers {
            assert!(refused(clicked), "{what}");
            assert!(refused(
                app.run(AutomationStep::hover(Selector::id("Under")))
            ));
            // The keyboard still reaches it, as it does for someone at the terminal.
            app.run(AutomationStep::focus(Selector::id("Under")))
                .unwrap();
            assert_eq!(app.press(KeyCode::Enter), ["Under"], "{what}");
        } else {
            assert_eq!(clicked.unwrap(), ["Under"], "{what}");
        }
        assert!(!app.id("Beside").covered, "{what}");
        assert_eq!(app.click("Beside").unwrap(), ["Beside"], "{what}");
    }

    let mut app = show(move |_, report| {
        VStack::new()
            .child(button("Under", report))
            .child(button("Beside", report))
            .child(Modal::new().child(button("Close", report)))
            .into()
    });
    assert!(app.id("Under").covered && app.id("Beside").covered);
    assert!(refused(app.click("Beside")));
    // The dialog holds focus, so a step that says it moved it out would be wrong.
    assert!(refused(
        app.run(AutomationStep::focus(Selector::id("Beside")))
    ));
    assert!(app.id("Close").focused);
    assert_eq!(app.click("Close").unwrap(), ["Close"]);

    // Being covered says nothing about what a container can do.
    let mut app = show(|log, report| {
        let card = Element::from(DragSource::new().child(button("Open", report)));
        let page = VStack::new().child(card.automation_id("card"));
        match log.last() {
            Some(_) => page.child(Modal::new().child(Text::new("Sure?"))).into(),
            None => page.into(),
        }
    });
    let before = app.id("card");
    assert!(before.actionable && before.actions.contains(&SemanticAction::Click));
    app.click("card").unwrap();
    let after = app.id("card");
    assert!(after.covered && !after.actionable);
    assert_eq!(after.actions, before.actions);
}

#[test]
fn a_control_playing_its_exit_leaves_the_tree_and_frees_its_id() {
    let slow = TransitionConfig {
        duration: Duration::from_millis(500),
        easing: Easing::Linear,
    };
    // Every press replaces the button by another with the same ID while the old one fades.
    let mut app = show(|log, report| {
        let key = format!("page {}", log.len());
        let page = Animated::new(button("Next", report)).auto_exit(ExitAnimation::new(500));
        ZStack::new().child(page.key(key)).into()
    });
    assert_eq!(app.click("Next").unwrap(), ["Next"]);
    assert_eq!(app.click("Next").unwrap(), ["Next"]);

    let mut app = show(move |log, report| {
        let dialog = Modal::new()
            .title("Bye")
            .animation(VisibilityAnimation::new().exit(slow))
            .child(button("Close", report));
        let mut page = VStack::new().child(button("Under", report));
        if log.is_empty() {
            page = page.child(Element::from(dialog).key("dialog"));
        }
        page.into()
    });
    app.run(AutomationStep::advance(slow.duration)).unwrap();
    app.click("Close").unwrap();
    assert!(app.app.snapshot().frame.plain_text().contains("Bye"));
    assert!(app.find(|node| node.role == SemanticRole::Dialog).is_none());
    assert!(!app.id("Under").covered);
}

fn tabbed_stack(log: &[String], report: &Callback<String>) -> VStack {
    let report = report.clone();
    let active = log.last().and_then(|tab| tab.parse().ok()).unwrap_or(1);
    VStack::new()
        .border(true)
        .title_prefix(" Dock ")
        .tab_titles(["Files", "Logs", "Unreachable"])
        .active_tab(active)
        .on_tab_change(Callback::new(move |event: TabsEvent| {
            report.emit(event.index.to_string())
        }))
}

fn tabbed_frame(log: &[String], report: &Callback<String>, edge: TabEdge) -> Frame {
    let report = report.clone();
    let active = log.last().and_then(|tab| tab.parse().ok()).unwrap_or(1);
    Frame::new()
        .tab_edge(edge)
        .tab_titles(["Files", "Logs", "Unreachable"])
        .active_tab(active)
        .on_tab_change(Callback::new(move |event: TabsEvent| {
            report.emit(event.index.to_string())
        }))
}

#[test]
fn border_tabs_are_named_tabs_that_click_like_the_mouse() {
    for which in 0..3 {
        // Room for two tabs and the start of the third.
        let width = Length::Px(if which == 0 { 28 } else { 21 });
        let mut app = show(move |log, report| {
            let body = button("Body", report);
            let panel: Element = match which {
                0 => tabbed_stack(log, report).width(width).child(body).into(),
                1 => tabbed_frame(log, report, TabEdge::Top)
                    .width(width)
                    .child(body)
                    .into(),
                _ => tabbed_frame(log, report, TabEdge::Bottom)
                    .width(width)
                    .child(body)
                    .into(),
            };
            HStack::new().child(panel.automation_id("panel")).into()
        });
        let panel = app.id("panel");
        let order: Vec<_> = panel.children.iter().map(|child| child.role).collect();
        let expected = match which {
            2 => [SemanticRole::Button, SemanticRole::Group],
            _ => [SemanticRole::Group, SemanticRole::Button],
        };
        assert_eq!(order, expected);
        let strip = panel
            .children
            .iter()
            .find(|child| child.role == SemanticRole::Group)
            .unwrap();
        assert_eq!(strip.name.as_deref(), (which == 0).then_some("Dock"));

        let rows = app.app.snapshot().frame.to_fixed_grid_lines();
        let mut selected = Vec::new();
        for tab in &strip.children {
            let name = tab.name.as_deref().unwrap();
            let bounds = tab.clipped_bounds;
            if tab.selected == Some(true) {
                selected.push(name);
            }
            if name == "Unreachable" {
                // The border ends before it does.
                assert!(bounds.w < 11, "{tab:#?}");
            } else {
                let row = &rows[bounds.y as usize];
                let shown: String = row
                    .chars()
                    .skip(bounds.x as usize)
                    .take(usize::from(bounds.w))
                    .collect();
                assert!(shown.contains(name), "{name:?} is not at {bounds:?}: {row}");
            }
            assert_eq!(tab.actionable, tab.in_view);
            assert_eq!(tab.actions.is_empty(), !tab.in_view, "{tab:#?}");
        }
        assert_eq!(selected, ["Logs"]);
        let files = Selector::role(SemanticRole::Tab).name("Files");
        assert_eq!(app.run(AutomationStep::click(files)).unwrap(), ["0"]);
    }

    // The title and the border cell after it are not part of the first tab.
    let mut app = show(|log, report| tabbed_stack(log, report).into());
    for x in 1..=7 {
        assert!(app.click_cell(x, 0).is_empty());
    }
    assert_eq!(app.click_cell(8, 0), ["0"]);

    // `@tab-list` still means the one `Tabs` widget.
    let mut app = show(|log, report| {
        let tabs = Tabs::new().tabs([Tab::new("Home")]).focusable(true);
        VStack::new()
            .child(tabs)
            .child(tabbed_stack(log, report))
            .into()
    });
    app.run(AutomationStep::focus(Selector::role(SemanticRole::TabList)))
        .unwrap();
}

#[test]
fn a_stack_cut_off_on_its_left_draws_its_tabs_where_they_click() {
    let row = |cut: i16| {
        let app = show(move |log, report| {
            let area = Rect {
                x: -cut,
                y: 0,
                w: 32,
                h: 3,
            };
            let stack = tabbed_stack(log, report).tab_titles(["Files", "日本", "Rest"]);
            Canvas::new().child_at(area, stack).into()
        });
        let row = app.app.snapshot().frame.to_fixed_grid_lines()[0].clone();
        let tabs = app.app.snapshot().semantics.nodes();
        let tabs = tabs.filter(|node| node.role == SemanticRole::Tab);
        let bounds: Vec<_> = tabs.map(|tab| tab.bounds.x + cut).collect();
        (row, bounds)
    };
    // One character per cell: a wide one is followed by a blank, which is what its half shows.
    let (whole, places) = row(0);
    for cut in 1..=20 {
        let (shown, moved) = row(cut);
        let rest: String = whole.chars().skip(cut as usize).collect();
        assert_eq!(shown.trim_end(), rest.trim_end(), "{cut}");
        assert_eq!(moved, places);
    }
}

#[test]
fn a_named_group_of_controls_takes_no_click_meant_for_one_of_them() {
    let mut app = show(|_, report| {
        let tools = HStack::new()
            .child(button("Cut", report))
            .child(button("Paste", report));
        let tools = Element::from(tools).semantic_role(SemanticRole::Toolbar);
        let only = Frame::new()
            .border(false)
            .width(Length::Px(8))
            .height(Length::Px(1))
            .child(button("Save", report));
        let only = Element::from(only).semantic_role(SemanticRole::Button);
        VStack::new()
            .child(tools.automation_id("tools"))
            .child(only.automation_id("only"))
            .into()
    });
    assert_eq!(app.id("tools").actions, [SemanticAction::Focus]);
    assert!(refused(app.click("tools")));
    app.run(AutomationStep::focus(Selector::id("tools")))
        .unwrap();
    assert_eq!(app.press(KeyCode::Enter), ["Cut"]);

    let click = app.click("only");
    let lands = app.id("only").actions.contains(&SemanticAction::Click);
    assert!(lands && click.unwrap() == ["Save"]);
}

#[test]
fn a_control_among_many_is_covered_only_where_another_overlaps_it() {
    let mut app = show(|_, report| {
        let names = ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j"];
        let mut canvas = Canvas::new().passthrough(true);
        for (row, name) in names.into_iter().enumerate() {
            // The last one is back on the first row.
            let area = Rect {
                x: 0,
                y: (row % 9) as i16,
                w: 9,
                h: 1,
            };
            canvas = canvas.child_at(area, button(name, report));
        }
        canvas.into()
    });
    assert!(app.id("a").covered && refused(app.click("a")));
    for name in ["b", "i", "j"] {
        assert_eq!(app.click(name).unwrap(), [name]);
    }
}

/// Containers the pointer reaches for a wheel, a drag or their border list `click` exactly where
/// a click at their center does something, whoever ends up handling it.
#[test]
fn containers_list_click_only_where_a_click_does_something() {
    fn text(content: &'static str) -> Element {
        Text::new(content).into()
    }
    fn rows(count: usize) -> impl Iterator<Item = Element> {
        (0..count).map(|row| Text::new(format!("row {row}")).into())
    }
    fn tall(child: impl Into<Element>) -> Element {
        VStack::new().height(Length::Px(5)).child(child).into()
    }
    fn region(report: &Callback<String>, child: impl Into<Element>) -> Element {
        let report = report.clone();
        MouseRegion::new()
            .on_click(Callback::new(move |_| report.emit("region".into())))
            .child(child)
            .into()
    }
    fn source() -> DragSource {
        DragSource::new().on_drag_start(|_| Some(Box::new(1_u32) as Box<dyn DragPayload>))
    }
    fn target() -> DropTarget {
        DropTarget::new().on_drop(Callback::new(|_| ()))
    }
    fn draggable() -> MouseRegion {
        MouseRegion::new().on_drag(Callback::new(|_| ()))
    }
    fn split(panes: usize) -> Splitter {
        Splitter::vertical().children((0..panes).map(|_| text("pane")))
    }
    fn marked(element: impl Into<Element>) -> Element {
        element.into().automation_id("it")
    }
    type Case = (&'static str, bool, fn(&Callback<String>) -> Element);
    let cases: [Case; 32] = [
        ("rows", false, |_| {
            marked(ScrollView::new().children(rows(30)))
        }),
        ("focusable rows", true, |_| {
            marked(ScrollView::new().focusable(true).children(rows(30)))
        }),
        ("rows around a button", true, |report| {
            let list = ScrollView::new().child(text("a")).child(text("b"));
            tall(marked(
                list.child(button("Mid", report))
                    .child(text("c"))
                    .child(text("d")),
            ))
        }),
        ("a track in the middle", true, |_| {
            let list = ScrollView::new().width(Length::Px(1)).scrollbar(true);
            wide(marked(list.children(rows(30))))
        }),
        ("drop target", false, |_| {
            marked(target().child(text("Trash")))
        }),
        ("drop target in a clickable row", true, |report| {
            region(report, marked(target().child(text("Trash"))))
        }),
        ("drop target around a button", true, |report| {
            marked(target().child(button("Mid", report)))
        }),
        ("drag source", false, |_| {
            marked(source().child(text("Card")))
        }),
        ("focusable drag source", true, |_| {
            marked(source().focusable(true).child(text("Card")))
        }),
        ("drag source in a clickable row", true, |report| {
            region(report, marked(source().child(text("Card"))))
        }),
        ("drag source around a button", true, |report| {
            marked(source().child(button("Mid", report)))
        }),
        ("splitter", false, |_| marked(split(2))),
        ("focusable splitter", false, |_| {
            marked(split(2).focusable(true))
        }),
        ("focusable splitter, second handle", true, |_| {
            marked(split(4).focusable(true).weights([1.0, 3.0, 2.0, 2.0]))
        }),
        ("splitter around a button", true, |report| {
            let gap = Spacer::new().height(Length::Px(7));
            let mid = VStack::new().child(gap).child(button("Mid", report));
            let panes = [text("a"), mid.into(), text("b")];
            marked(Splitter::vertical().children(panes))
        }),
        ("pan view", false, |_| {
            marked(PanView::new().drag_to_pan(true).child(text("Map")))
        }),
        ("focusable pan view", true, |_| {
            marked(
                PanView::new()
                    .drag_to_pan(true)
                    .focusable(true)
                    .child(text("Map")),
            )
        }),
        ("clickable region", true, |report| {
            marked(region(report, text("Card")))
        }),
        ("region with a hole in the middle", false, |report| {
            let report = report.clone();
            let edge = MouseRegion::new()
                .on_click(Callback::new(move |_| report.emit("edge".into())))
                .hit_test(|x, _| x == 0);
            marked(edge.child(text("Card")))
        }),
        ("draggable region", false, |_| {
            marked(draggable().child(text("Handle")))
        }),
        ("draggable region around a button", true, |report| {
            marked(draggable().child(button("Mid", report)))
        }),
        (
            "click-through region over a clickable row",
            true,
            |report| {
                let handle = draggable().click_through(true).child(text("Handle"));
                region(report, marked(handle))
            },
        ),
        ("document to read", false, |_| {
            marked(DocumentView::new("a\nb\nc").focusable(false))
        }),
        ("document in a clickable row", false, |report| {
            let document = DocumentView::new("a\nb\nc").focusable(false);
            region(report, marked(document))
        }),
        ("document that passes clicks on", true, |report| {
            let document = DocumentView::new("a\nb\nc").focusable(false);
            region(report, marked(document.passthrough_clicks(true)))
        }),
        ("focusable document", true, |_| {
            marked(DocumentView::new("a\nb\nc"))
        }),
        ("tabbed frame", false, |report| {
            let tabs = tabbed_frame(&[], report, TabEdge::Top);
            marked(tabs.child(text("a")).child(text("b")))
        }),
        ("tabbed frame around a button", true, |report| {
            let frame = tabbed_frame(&[], report, TabEdge::Top);
            let frame = frame.width(Length::Px(9)).height(Length::Px(3));
            wide(marked(frame.child(button("Mid", report))))
        }),
        ("titled frame", false, |report| {
            marked(clickable_title(report).child(text("body")))
        }),
        ("one-row titled frame", true, |report| {
            let frame = clickable_title(report).height(Length::Px(1));
            wide(marked(frame.width(Length::Px(9))))
        }),
        ("tabbed stack", false, |report| {
            marked(tabbed_stack(&[], report).child(text("a")).child(text("b")))
        }),
        ("tabbed stack around text", false, |report| {
            marked(tabbed_stack(&[], report).child(text("a")))
        }),
    ];
    for (what, expected, view) in cases {
        let mut app = show(move |_, report| view(report));
        let node = app.id("it");
        let bounds = node.clipped_bounds;
        let (x, y) = (
            bounds.x as u16 + bounds.w / 2,
            bounds.y as u16 + bounds.h / 2,
        );
        let look = |app: &Shown<_>| {
            let shown = app.app.snapshot();
            (
                format!("{:?}", shown.semantics.root),
                shown.frame.plain_text(),
            )
        };
        let before = look(&app);
        let reported = app.click_cell(x, y);
        let after = look(&app);
        let acted = !reported.is_empty() || before != after;
        let frame = after.1;
        assert_eq!(acted, expected, "a click on {what} at {x},{y}:\n{frame}");
        let listed = node.actions.contains(&SemanticAction::Click);
        assert_eq!(listed, acted, "{what}: {node:#?}");

        let mut app = show(move |_, report| view(report));
        let by_selector = app.click("it");
        match by_selector {
            Ok(again) => assert!(listed && again == reported, "{what}: {again:?}"),
            error => assert!(!listed && refused(error), "{what}"),
        }
    }
}

/// `PanView` lists `scroll` exactly where a wheel tick moves it.
#[test]
fn a_pan_view_scrolls_by_id_while_the_wheel_can_move_it() {
    for (what, rows, wheel, scrolls) in [
        ("tall map", 40, true, true),
        ("map that fits", 2, true, false),
        ("map without the wheel", 40, false, false),
    ] {
        let mut app = show(move |_, _| {
            let rows = (0..rows).map(|row| Text::new(format!("row {row}")).into());
            let map = VStack::new()
                .height(Length::Auto)
                .children(rows.collect::<Vec<Element>>());
            Element::from(PanView::new().wheel_to_pan(wheel).child(map)).automation_id("map")
        });
        let listed = app.id("map").actions.contains(&SemanticAction::Scroll);
        assert_eq!(listed, scrolls, "{what}");
        let before = app.app.snapshot().frame.plain_text();
        let down = AutomationScrollDirection::Down;
        let scrolled = app.run(AutomationStep::scroll(Some(Selector::id("map")), down));
        assert_eq!(scrolled.is_ok(), scrolls, "{what}");
        let after = app.app.snapshot().frame.plain_text();
        assert_eq!(before != after, scrolls, "{what}:\n{after}");
    }
}

fn wide(element: Element) -> Element {
    HStack::new().child(element).into()
}

fn clickable_title(report: &Callback<String>) -> Frame {
    let report = report.clone();
    let title =
        FrameLabel::new("Details").on_click(Callback::new(move |_| report.emit("title".into())));
    Frame::new().title(title)
}

#[test]
fn a_key_recorder_without_any_area_can_be_focused_by_id() {
    let mut app = show(|_, report| {
        let recorded = report.clone();
        let handler = KeyHandler::new(move |key: KeyEvent| {
            recorded.emit(format!("{:?}", key.code));
            true
        });
        let recorder = Element::from(KeyCapture::new().on_key(handler))
            .semantic_name("Shortcut")
            .automation_id("recorder");
        VStack::new()
            .child(button("First", report))
            .child(recorder)
            .into()
    });
    let node = app.id("recorder");
    assert_eq!(node.name.as_deref(), Some("Shortcut"));
    assert!(!node.in_view && node.actions == [SemanticAction::Focus]);
    app.run(AutomationStep::focus(Selector::id("recorder")))
        .unwrap();
    assert!(app.id("recorder").focused);
    assert_eq!(app.press(KeyCode::Char('k')), ["Char('k')"]);
}

#[test]
fn a_linked_scrollbar_reports_how_far_its_view_is_scrolled() {
    let view = |rows: usize| {
        let rows = (0..rows).map(|row| Element::from(Text::new(format!("row {row}"))));
        let list = Element::from(ScrollView::new().children(rows)).key("log");
        HStack::new()
            .child(list)
            .child(Element::from(Scrollbar::new("log")).automation_id("bar"))
            .into()
    };
    let mut app = show(move |_, _| view(40));
    let place = |app: &Shown<_>| {
        let range = app.id("bar").range.unwrap();
        (range.value, range.min, range.max)
    };
    assert_eq!(place(&app), (Some(0.0), Some(0.0), Some(26.0)));
    app.run(AutomationStep::scroll(
        Some(Selector::role(SemanticRole::ScrollView)),
        AutomationScrollDirection::Down,
    ))
    .unwrap();
    let shown = app.app.snapshot().frame.to_fixed_grid_lines()[0].clone();
    let (offset, ..) = place(&app);
    assert_ne!(offset, Some(0.0));
    let first = format!("row {}", offset.unwrap());
    assert!(shown.starts_with(&first), "{shown:?} at {offset:?}");

    let app = show(move |_, _| view(3));
    assert_eq!(app.id("bar").range, None);
}

#[test]
fn keyboard_pickup_says_what_moves_and_where_it_would_land() {
    let mut app = show(|_, _| {
        let card = DragSource::new()
            .focusable(true)
            .on_drag_start(|_| Some(Box::new(1_u32) as Box<dyn DragPayload>))
            .child(Text::new("Fix login"));
        let column = |id: &'static str, body: Element| {
            let target = DropTarget::new().on_drop(Callback::new(|_| ()));
            Element::from(target.child(body)).automation_id(id)
        };
        let secret = Input::new("hunter2").on_change(Callback::new(|_| ()));
        let vault = VStack::new()
            .child(Element::from(secret).sensitive_value(true))
            .child(Text::new("Vault"));
        VStack::new()
            .child(Element::from(card).automation_id("card"))
            .child(column("done", Text::new("Done").into()))
            .child(column("vault", vault.into()))
            .into()
    });
    let spoken = |app: &Shown<_>, id: &str| {
        let node = app.id(id);
        (node.name, node.value.and_then(|value| value.text))
    };
    let said = |name: &str, value: &str| (Some(name.to_owned()), Some(value.to_owned()));
    // At rest only the content has the name, so `text~Done` stays one node.
    for id in ["card", "done", "vault"] {
        assert_eq!(spoken(&app, id), (None, None));
    }
    app.run(AutomationStep::focus(Selector::id("card")))
        .unwrap();
    app.press(KeyCode::Char(' '));
    assert_eq!(spoken(&app, "card"), said("Fix login", "Picked up"));
    assert_eq!(spoken(&app, "done"), said("Done", "Insert before"));
    assert_eq!(spoken(&app, "vault"), (None, None));
    app.press(KeyCode::Down);
    app.press(KeyCode::End);
    assert_eq!(spoken(&app, "done"), (None, None));
    assert_eq!(spoken(&app, "vault"), said("Vault", "Insert after"));
    app.press(KeyCode::Esc);
    assert_eq!(spoken(&app, "card"), (None, None));
}

#[test]
fn a_badge_speaks_its_text_without_its_caps_and_leaves_its_child_clickable() {
    let mut app = show(|_, report| {
        let badge = Badge::new("3 new")
            .cap(CapStyle::Round)
            .child(button("Inbox", report));
        Element::from(badge).automation_id("badge")
    });
    let mut names = Vec::new();
    let mut left = vec![app.id("badge")];
    while let Some(node) = left.pop() {
        names.extend(node.name);
        left.extend(node.children);
    }
    names.sort_unstable();
    assert_eq!(names, ["3 new", "Inbox"]);
    assert_eq!(app.click("Inbox").unwrap(), ["Inbox"]);
}
