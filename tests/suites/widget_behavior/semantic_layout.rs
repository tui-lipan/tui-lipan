//! A snapshot reads like the screen: in the same order, with each part where it is painted.
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use tui_lipan::prelude::*;
use tui_lipan::{
    AutomationError, AutomationOptions, AutomationScrollDirection, AutomationSession,
    AutomationStep, CapturedFrame, CenterPin, CheckboxState, EffectScope, FocusScope, HexArea,
    HexAreaCursorEvent, LogBuffer, LogEntry, LogLevel, PanView, Selector, SemanticChecked,
    SemanticNode, SemanticRole, ValueSensitivity, WaitCondition,
};

struct Screen(Rc<dyn Fn(usize, Callback<()>) -> Element>);

/// Shows step 0, 1 and so on of a view, one more with each message or F5.
impl Component for Screen {
    type Message = ();
    type Properties = ();
    type State = usize;

    fn create_state(&self, _: &()) -> usize {
        0
    }

    fn update(&mut self, (): (), ctx: &mut Context<Self>) -> Update {
        ctx.state += 1;
        Update::full()
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        if key.code != KeyCode::F(5) {
            return KeyUpdate::unhandled(Update::none());
        }
        KeyUpdate::handled(self.update((), ctx))
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        (self.0)(ctx.state, ctx.link().callback(|()| ()))
    }
}

type App = AutomationSession<Screen>;

fn show(view: impl Fn(usize, Callback<()>) -> Element + 'static) -> App {
    let options = AutomationOptions::default().viewport(40, 12);
    AutomationSession::new(Screen(Rc::new(view)), options).unwrap()
}

fn press(app: &mut App, code: KeyCode, mods: KeyMods) {
    app.execute(AutomationStep::key(KeyEvent::new(code, mods)))
        .unwrap();
}

fn all(app: &App, role: SemanticRole) -> Vec<SemanticNode> {
    let tree = &app.snapshot().semantics;
    tree.nodes()
        .filter(|node| node.role == role)
        .cloned()
        .collect()
}

fn id(app: &App, id: &str) -> SemanticNode {
    let tree = &app.snapshot().semantics;
    let mut nodes = tree.nodes();
    nodes
        .find(|node| {
            node.automation_id
                .as_ref()
                .is_some_and(|a| a.as_ref() == id)
        })
        .unwrap_or_else(|| panic!("no #{id} in {tree:#?}"))
        .clone()
}

/// The cells of `frame` inside the visible part of `node`.
fn painted(frame: &CapturedFrame, node: &SemanticNode) -> String {
    let area = node.clipped_bounds;
    let row = &frame.to_fixed_grid_lines()[area.y as usize];
    row.chars()
        .skip(area.x as usize)
        .take(usize::from(area.w))
        .collect()
}

fn text(content: &'static str) -> Element {
    Text::new(content).into()
}

fn button(label: &'static str, on_click: &Callback<()>) -> Element {
    let on_click = on_click.clone();
    Button::new(label)
        .on_click(Callback::new(move |_| on_click.emit(())))
        .automation_id(label)
}

/// Every text and button under `#root`, in tree order, checked against the painted cells.
fn reading_order(app: &App) -> Vec<String> {
    let shown = app.snapshot();
    let root = id(app, "root");
    let mut stack = vec![&root];
    let mut names = Vec::new();
    while let Some(node) = stack.pop() {
        stack.extend(node.children.iter().rev());
        if matches!(node.role, SemanticRole::Text | SemanticRole::Button) {
            let name = node.name.clone().unwrap();
            let cells = painted(&shown.frame, node);
            assert!(
                cells.contains(&name),
                "{name:?} is not at {:?}",
                node.bounds
            );
            names.push(name);
        }
    }
    names
}

#[test]
fn containers_read_in_screen_order_with_each_child_where_it_is_painted() {
    type View = fn(&Callback<()>) -> Element;
    let cases: [(&str, View, &[&str]); 6] = [
        (
            "HStack",
            |go| {
                let row = HStack::new().border(true).gap(1).justify(Justify::End);
                row.child(button("a", go))
                    .child(text("b"))
                    .child(button("c", go))
                    .into()
            },
            &["a", "b", "c"],
        ),
        (
            "Center",
            |go| Center::new().child(button("middle", go)).into(),
            &["middle"],
        ),
        // The builder order is not the reading order.
        (
            "CenterPin",
            |go| {
                CenterPin::new()
                    .bottom(button("bottom", go))
                    .center(text("center"))
                    .top(button("top", go))
                    .into()
            },
            &["top", "center", "bottom"],
        ),
        (
            "StatusBar with a center",
            |go| {
                StatusBar::new()
                    .right(button("right", go))
                    .center(text("center"))
                    .left(text("left"))
                    .into()
            },
            &["left", "center", "right"],
        ),
        (
            "StatusBar without a center",
            |go| {
                StatusBar::new()
                    .right(button("right", go))
                    .left(text("left"))
                    .into()
            },
            &["left", "right"],
        ),
        // Tab follows the declaration, so the tree does too. Bounds give the track.
        (
            "Grid",
            |go| {
                Grid::new()
                    .columns([Length::Px(12), Length::Px(12)])
                    .rows([Length::Px(2), Length::Px(2)])
                    .cell(1, 1, button("last", go))
                    .cell(0, 0, button("first", go))
                    .cell(0, 1, text("beside"))
                    .into()
            },
            &["last", "first", "beside"],
        ),
    ];
    for (what, view, expected) in cases {
        let app = show(move |_, go| view(&go).automation_id("root"));
        assert_eq!(reading_order(&app), expected, "{what}");
        if what == "Center" {
            let middle = id(&app, "middle").bounds;
            let left = middle.x as u16;
            let right = 40 - left - middle.w;
            assert!(left.abs_diff(right) <= 1, "{middle:?}");
        }
        if what == "Grid" {
            let at = |name| (id(&app, name).bounds.x, id(&app, name).bounds.y);
            assert_eq!((at("first"), at("last")), ((0, 0), (12, 2)));
        }
    }
}

#[test]
fn a_clipped_item_reports_the_part_that_shows_and_clicks_there() {
    let mut app = show(|_, go| {
        let map = HStack::new()
            .width(Length::Px(30))
            .child(button("West", &go))
            .child(button("Middle", &go))
            .child(button("East", &go));
        let map = PanView::new()
            .width(Length::Px(10))
            .height(Length::Px(1))
            .offset((10, 0))
            .child(map);
        let rows = ["r0", "r1", "r2", "r3", "r4", "r5"];
        let rows = rows.map(|row| Frame::new().height(Length::Px(3)).child(button(row, &go)));
        let list = ScrollView::new()
            .height(Length::Px(5))
            .children(rows.map(Element::from));
        VStack::new()
            .child(HStack::new().height(Length::Px(1)).child(map))
            .child(list)
            .child(button("Below", &go))
            .into()
    });
    let frame = app.snapshot().frame.plain_text();
    // `West` is panned away and `East` is cut off at the viewport's edge.
    let (west, east) = (id(&app, "West"), id(&app, "East"));
    assert!(!west.in_view && !west.actionable, "{west:#?}\n{frame}");
    assert!(
        east.in_view && east.clipped_bounds.w < east.bounds.w,
        "{east:#?}\n{frame}"
    );
    let west = app.execute(AutomationStep::click(Selector::id("West")));
    assert!(matches!(west, Err(AutomationError::NotInView)), "{west:?}");
    app.execute(AutomationStep::click(Selector::id("East")))
        .unwrap();
    assert!(id(&app, "East").focused);

    // The list shows one and a half rows. The button of the second has its center in view.
    assert_eq!(id(&app, "r1").clipped_bounds, id(&app, "r1").bounds);
    app.execute(AutomationStep::click(Selector::id("r1")))
        .unwrap();
    assert!(id(&app, "r1").focused);
    let below = id(&app, "Below").bounds;
    for row in ["r2", "r5"] {
        let step = AutomationStep::click(Selector::id(row));
        let missed = app.execute(step);
        assert!(
            matches!(
                missed,
                Err(AutomationError::NoMatch { .. } | AutomationError::NotInView)
            ),
            "{row}: {missed:?}"
        );
    }
    let list = Selector::role(SemanticRole::ScrollView);
    for _ in 0..3 {
        let down = AutomationScrollDirection::Down;
        app.execute(AutomationStep::scroll(Some(list.clone()), down))
            .unwrap();
    }
    let shown: Vec<_> = all(&app, SemanticRole::Button)
        .into_iter()
        .filter(|node| node.in_view && node.bounds.y > 0 && node.bounds.y < below.y)
        .collect();
    assert!(!shown.is_empty());
    for node in shown {
        let cells = painted(&app.snapshot().frame, &node);
        assert!(cells.contains(node.name.as_deref().unwrap()), "{cells:?}");
    }
}

#[test]
fn decoration_keeps_its_words_and_its_child_keeps_its_identity() {
    // A labelled divider is a separator around its text.
    let app = show(|_, _| Divider::horizontal().label(Text::new("Recent")).into());
    let [divider] = &all(&app, SemanticRole::Separator)[..] else {
        panic!("one separator")
    };
    assert_eq!(divider.children[0].name.as_deref(), Some("Recent"));
    assert!(divider.actions.is_empty() && divider.value.is_none());

    // Changing an effect every step neither replaces nor disables what is under it.
    let mut app = show(|step, go| {
        let scope = EffectScope::new().child(button("Save", &go));
        match step % 2 {
            0 => scope.into(),
            _ => scope.dim_by(0.5).into(),
        }
    });
    let before = id(&app, "Save");
    app.execute(AutomationStep::click(Selector::id("Save")))
        .unwrap();
    let after = id(&app, "Save");
    assert!(after.focused && after.actionable);
    assert_eq!((after.id, after.bounds), (before.id, before.bounds));
}

/// A heading reads the same as glyph art and as the plain text a small area falls back to.
#[cfg(feature = "big-text")]
#[test]
fn a_big_heading_keeps_its_name_when_it_falls_back_to_plain_text() {
    let mut app = show(|_, _| tui_lipan::BigText::new().text("Hi").plain_fallback());
    let art = app.snapshot().frame.plain_text();
    let heading = all(&app, SemanticRole::Heading).remove(0);
    app.execute(AutomationStep::resize(6, 1)).unwrap();
    let plain = app.snapshot().frame.plain_text();
    assert!(
        !art.contains("Hi") && plain.contains("Hi"),
        "{art}\n{plain}"
    );
    let small = all(&app, SemanticRole::Heading).remove(0);
    assert_eq!(heading.name.as_deref(), Some("Hi"));
    assert_eq!((small.name, small.id), (heading.name, heading.id));
}

#[test]
fn a_byte_selection_is_a_value_that_follows_the_keyboard_and_can_be_withheld() {
    let hex = |sensitive: bool| {
        let place = Rc::new(Cell::new((0, None)));
        show(move |_, moved| {
            let (cursor, anchor) = place.get();
            let place = place.clone();
            let hex = HexArea::new(vec![0xCA, 0xFE, 0xBA, 0xBE])
                .cursor(cursor)
                .anchor(anchor)
                .on_cursor_change(Callback::new(move |event: HexAreaCursorEvent| {
                    place.set((event.cursor, event.anchor));
                    moved.emit(());
                }));
            Element::from(hex)
                .sensitive_value(sensitive)
                .automation_id("bytes")
        })
    };
    let value = |app: &App| id(app, "bytes").value.unwrap();
    let mut app = hex(false);
    app.execute(AutomationStep::focus(Selector::id("bytes")))
        .unwrap();
    assert_eq!(value(&app).text.as_deref(), Some("4 bytes, offset 0"));
    let shift = KeyMods {
        shift: true,
        ..KeyMods::NONE
    };
    press(&mut app, KeyCode::Right, shift);
    press(&mut app, KeyCode::Right, shift);
    assert_eq!(
        value(&app).text.as_deref(),
        Some("4 bytes, offset 2, 3 selected")
    );
    press(&mut app, KeyCode::Left, KeyMods::NONE);
    assert!(!value(&app).text.unwrap().contains("selected"));

    let app = hex(true);
    assert_eq!(value(&app).text, None);
    assert_eq!(value(&app).sensitivity, ValueSensitivity::Sensitive);
}

#[test]
fn a_log_row_keeps_its_id_while_a_filter_moves_it() {
    let mut log = LogBuffer::new(10);
    for line in ["boot", "warn: disk", "ready", "warn: fan"] {
        log.push(LogEntry::new(LogLevel::Info, line));
    }
    let mut app = show(move |step, _| {
        let filter = ["", "warn", "fan", ""][step];
        LogView::new().buffer(&log).filter(filter).into()
    });
    // Filtering runs in the background, so wait for the rows it leaves.
    let rows = |app: &mut App, count: usize| -> Vec<_> {
        let row = Selector::role(SemanticRole::ListItem);
        let settled = WaitCondition::count(row, count);
        app.execute(AutomationStep::wait_for(settled, Duration::from_secs(5)))
            .unwrap();
        let rows = all(app, SemanticRole::ListItem).into_iter();
        rows.map(|row| (row.name.unwrap(), row.id)).collect()
    };
    let every = rows(&mut app, 4);
    press(&mut app, KeyCode::F(5), KeyMods::NONE);
    assert_eq!(rows(&mut app, 2), [every[1].clone(), every[3].clone()]);
    press(&mut app, KeyCode::F(5), KeyMods::NONE);
    assert_eq!(rows(&mut app, 1), [every[3].clone()]);
    press(&mut app, KeyCode::F(5), KeyMods::NONE);
    assert_eq!(rows(&mut app, 4), every);
}

#[test]
fn a_contained_row_keeps_tab_inside_until_focus_is_moved_out() {
    let mut app = show(|_, go| {
        let bar = HStack::new()
            .focus_scope(FocusScope::Contain)
            .child(button("one", &go))
            .child(button("two", &go));
        VStack::new()
            .child(button("before", &go))
            .child(bar)
            .child(button("after", &go))
            .into()
    });
    let focused = |app: &App| {
        let mut buttons = all(app, SemanticRole::Button).into_iter();
        buttons.find(|node| node.focused).unwrap().name.unwrap()
    };
    let focus = |app: &mut App, name: &'static str| {
        app.execute(AutomationStep::focus(Selector::id(name)))
            .unwrap();
    };
    focus(&mut app, "one");
    let mut visited = Vec::new();
    for _ in 0..3 {
        press(&mut app, KeyCode::Tab, KeyMods::NONE);
        visited.push(focused(&app));
    }
    assert_eq!(visited, ["two", "one", "two"]);
    press(&mut app, KeyCode::BackTab, KeyMods::NONE);
    press(&mut app, KeyCode::BackTab, KeyMods::NONE);
    assert_eq!(focused(&app), "two");
    focus(&mut app, "after");
    press(&mut app, KeyCode::BackTab, KeyMods::NONE);
    assert_eq!(focused(&app), "before");
}

#[test]
fn space_settles_a_mixed_checkbox_to_checked_then_toggles() {
    struct Consent;
    impl Component for Consent {
        type Message = CheckboxState;
        type Properties = ();
        type State = CheckboxState;

        fn create_state(&self, _: &()) -> CheckboxState {
            CheckboxState::Indeterminate
        }

        fn update(&mut self, state: CheckboxState, ctx: &mut Context<Self>) -> Update {
            ctx.state = state;
            Update::full()
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            Checkbox::new(false)
                .state(ctx.state)
                .label("All")
                .on_toggle(ctx.link().callback(|event: CheckboxEvent| event.state))
                .automation_id("all")
        }
    }
    let options = AutomationOptions::default().viewport(20, 2);
    let mut app = AutomationSession::new(Consent, options).unwrap();
    app.execute(AutomationStep::focus(Selector::id("all")))
        .unwrap();
    let mut seen = Vec::new();
    for _ in 0..4 {
        let tree = &app.snapshot().semantics;
        let node = tree.nodes().find(|node| node.automation_id.is_some());
        seen.push(node.unwrap().checked.unwrap());
        let space = KeyEvent::new(KeyCode::Char(' '), KeyMods::NONE);
        app.execute(AutomationStep::key(space)).unwrap();
    }
    use SemanticChecked::{False, Mixed, True};
    assert_eq!(seen, [Mixed, True, False, True]);
}
