use std::cell::RefCell;
use std::rc::Rc;

use tui_lipan::host::{
    HostEvent, HostProfile, HostSemanticAction, HostSemanticActionKind, HostedApp, PixelSize,
    PresentOutcome, Wait,
};
use tui_lipan::prelude::*;
use tui_lipan::{
    AutomationOptions, AutomationSession, AutomationStep, CalendarLocale, DateRangeEvent,
    FormState, Key, NumberInputEvent, NumberInputState, Selector, SemanticAction, SemanticLive,
    SemanticNode, SemanticRole, SemanticTree, StringValidator, TestBackend, TimeOfDay,
    ValidationError, Validator, Weekday,
};

fn failure(message: &'static str) -> ValidationError {
    ValidationError {
        message: message.into(),
    }
}

#[test]
fn validation_tracks_dependencies_focus_order_and_late_results() {
    let mut form = FormState::new()
        .field("name", "")
        .focus_key("name", "account:name")
        .validator("name", StringValidator::new().required("Required"))
        .require_async("name", true)
        .field("repeat", "")
        .cross_validator(
            "repeat",
            Validator::new().rule(|state: &FormState| {
                if state.value("name") == state.value("repeat") {
                    Ok(())
                } else {
                    Err(failure("Mismatch"))
                }
            }),
        );
    assert!(form.visible_error("name").is_none());
    assert!(form.begin_validation("name").is_none());
    assert!(!form.validate());
    assert_eq!(form.first_invalid(), Some(Key::from("account:name")));
    assert_eq!(form.visible_error("name"), Some(failure("Required")));
    assert!(form.set_value("name", "A"));
    let old = form.begin_validation("name").unwrap();
    assert!(form.pending("name"));
    assert!(form.set_value("name", "B"));
    assert!(form.set_value("name", "A"));
    assert!(!form.finish_validation(old, Ok(())));
    assert!(!form.is_valid());
    let first = form.begin_validation("name").unwrap();
    let latest = form.begin_validation("name").unwrap();
    assert!(!form.finish_validation(first, Err(failure("Late"))));
    assert!(form.finish_validation(latest.clone(), Ok(())));
    assert!(!form.finish_validation(latest, Err(failure("Duplicate"))));
    assert_eq!(form.first_invalid(), Some(Key::from("repeat")));
    assert_eq!(form.visible_error("repeat"), Some(failure("Mismatch")));
    assert!(form.set_value("repeat", "A"));
    assert!(form.is_dirty() && form.validate());
    form.mark_clean();
    assert!(!form.dirty("name") && !form.touched("repeat"));
    let after_save = form.begin_validation("name").unwrap();
    assert!(form.set_value("repeat", "B"));
    form.reset();
    assert_eq!(form.value("repeat"), Some("A"));
    assert!(!form.is_dirty() && !form.finish_validation(after_save, Ok(())));
}

struct Editor;
enum Edit {
    Number(NumberInputEvent),
    Submit,
}

impl Component for Editor {
    type Message = Edit;
    type Properties = ();
    type State = (NumberInputState, FormState);

    fn create_state(&self, _: &()) -> Self::State {
        (
            NumberInputState::default(),
            FormState::new()
                .field("pin", "secret")
                .validator("pin", StringValidator::new().min_length(8, "Too short")),
        )
    }

    fn update(&mut self, msg: Edit, ctx: &mut Context<Self>) -> Update {
        match msg {
            Edit::Number(ev) => ctx.state.0.apply(&ev),
            Edit::Submit => {
                if !ctx.state.1.validate()
                    && let Some(key) = ctx.state.1.first_invalid()
                {
                    ctx.request_focus(key);
                }
            }
        }
        Update::render()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let form = &ctx.state.1;
        ui! {
            Form::new().name("Account") => {
                Field::new("Rate").reserve_error_row(true) => {
                    NumberInput::bound(&ctx.state.0)
                        .min(-2.0)
                        .max(2.0)
                        .step(0.1)
                        .on_change(ctx.link().callback(Edit::Number))
                        .key("rate"),
                },
                form.field_view("pin", "PIN").required(true).reserve_error_row(true) => {
                    form.input("pin").unwrap().mask(Some('*')).automation_id("private"),
                },
                Button::new("Save")
                    .on_click(ctx.link().callback(|_| Edit::Submit))
                    .automation_id("save"),
            }
        }
    }
}

fn press<C: Component>(app: &mut TestBackend<C>, key: KeyCode) {
    app.send_key(KeyEvent::new(key, KeyMods::NONE)).unwrap();
}

#[test]
fn number_accepts_intermediate_paste_and_honors_cancel_bounds_and_blur() {
    let mut app = TestBackend::new(Editor);
    app.render();
    assert!(app.focus_key(&Key::from("rate")));
    // Passing through an empty optional field commits no value and no error.
    press(&mut app, KeyCode::Tab);
    assert!(app.state().0.error().is_none());
    app.focus_prev();
    press(&mut app, KeyCode::Char('-'));
    assert_eq!(app.state().0.draft().text(), "-");
    assert_eq!(app.state().0.value(), None);
    assert!(app.send_paste("1.").unwrap());
    assert_eq!(app.state().0.draft().text(), "-1.");
    assert_eq!(app.state().0.value(), None);
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.state().0.value(), Some(-1.0));
    assert!(app.send_paste("0").unwrap());
    press(&mut app, KeyCode::Enter);
    assert!(app.state().0.error().is_some());
    assert_eq!(app.state().0.value(), Some(-1.0));
    press(&mut app, KeyCode::Esc);
    assert_eq!(app.state().0.draft().text(), "-1");
    assert!(app.state().0.error().is_none());
    assert!(app.send_paste(".2").unwrap());
    press(&mut app, KeyCode::Tab);
    assert_eq!(app.state().0.value(), Some(-1.2));
    assert_eq!(app.focused_key(), Some(&Key::from("pin")));
    app.focus_prev();
    press(&mut app, KeyCode::Down);
    assert_eq!(app.state().0.draft().text(), "-1.3");
    press(&mut app, KeyCode::PageDown);
    assert_eq!(app.state().0.value(), Some(-2.0));
}

#[test]
fn submit_names_and_focuses_invalid_input_without_unmasking_or_moving_controls() {
    let mut app =
        AutomationSession::new(Editor, AutomationOptions::default().viewport(36, 18)).unwrap();
    let before = app
        .snapshot()
        .semantics
        .nodes()
        .find(|n| n.name.as_deref() == Some("Save"))
        .unwrap()
        .bounds;
    app.execute(AutomationStep::click(Selector::id("save")))
        .unwrap();
    assert_eq!(app.discover(&Selector::id("private")).len(), 1);
    let snap = app.snapshot();
    let pin = snap
        .semantics
        .nodes()
        .find(|n| n.role == SemanticRole::TextBox && n.name.as_deref() == Some("PIN *"))
        .unwrap();
    assert!(pin.focused && pin.invalid);
    assert_eq!(pin.description.as_deref(), Some("Too short"));
    assert!(pin.text.as_ref().unwrap().masked);
    assert!(
        !snap
            .frame
            .to_fixed_grid_lines()
            .join("\n")
            .contains("secret")
    );
    assert!(app.discover(&Selector::text_contains("secret")).is_empty());
    assert_eq!(
        snap.semantics
            .nodes()
            .find(|n| n.name.as_deref() == Some("Save"))
            .unwrap()
            .bounds,
        before
    );
}

#[test]
fn keyboard_form_focus_and_validation_agree_across_hosts() {
    // A native window may announce the old control if a focus request is
    // committed one presentation later than the validation error.
    use tui_lipan::host::HostSize;
    let app = || App::new().focus_policy(FocusPolicy::Auto);
    let mut session = AutomationSession::with_app(
        app(),
        Editor,
        (),
        AutomationOptions::default().viewport(36, 18),
    )
    .unwrap();
    let mut profile = HostProfile::new(
        36,
        18,
        PixelSize {
            width: 10,
            height: 20,
        },
    );
    profile.clock = tui_lipan::ClockMode::Controlled;
    let mut window = HostedApp::new(app(), Editor, (), profile, ()).unwrap();
    let compare = |window: &mut HostedApp<Editor>, session: &AutomationSession<Editor>, role| {
        let expected = &session.snapshot().semantics;
        // IDs and generation counters belong to each host. Compare the
        // controls as a screen reader encounters them, in traversal order.
        let controls = |tree: &SemanticTree| {
            tree.nodes()
                .filter(|n| {
                    matches!(
                        n.role,
                        SemanticRole::SpinButton | SemanticRole::TextBox | SemanticRole::Button
                    )
                })
                .map(|n| {
                    (
                        n.role,
                        n.name.clone(),
                        n.description.clone(),
                        n.value.clone(),
                        n.range,
                        n.focused,
                        n.enabled,
                        n.invalid,
                        n.actions.clone(),
                        n.clipped_bounds,
                        n.text.as_ref().map(|text| text.masked),
                    )
                })
                .collect::<Vec<_>>()
        };
        let mut last = None;
        while window.advance().unwrap() == Wait::Now {
            if let Some(frame) = window.frame().unwrap() {
                let generation = frame.generation;
                window.presented(generation, PresentOutcome::Presented);
                let actual = window.semantics();
                assert_eq!(actual.viewport, expected.viewport);
                assert_eq!(controls(&actual), controls(expected));
                assert_eq!(
                    actual
                        .nodes()
                        .filter(|n| n.focused)
                        .map(|n| n.role)
                        .collect::<Vec<_>>(),
                    [role]
                );
                last = Some(actual);
            }
        }
        last.expect("the host presents the updated form")
    };
    compare(&mut window, &session, SemanticRole::SpinButton);
    for (code, role) in [
        (KeyCode::Up, SemanticRole::SpinButton),
        (KeyCode::Tab, SemanticRole::TextBox),
        (KeyCode::Tab, SemanticRole::Button),
    ] {
        let event = KeyEvent::new(code, KeyMods::NONE);
        session.execute(AutomationStep::key(event)).unwrap();
        window.dispatch(HostEvent::Key(event));
        compare(&mut window, &session, role);
    }
    session.execute(AutomationStep::resize(24, 18)).unwrap();
    window.dispatch(HostEvent::Resize(HostSize::new(24, 18)));
    compare(&mut window, &session, SemanticRole::Button);
    let enter = KeyEvent::new(KeyCode::Enter, KeyMods::NONE);
    session.execute(AutomationStep::key(enter)).unwrap();
    window.dispatch(HostEvent::Key(enter));
    let tree = compare(&mut window, &session, SemanticRole::TextBox);
    let pin = tree.nodes().find(|node| node.focused).unwrap();
    assert!(pin.invalid && pin.text.as_ref().unwrap().masked);
    assert_eq!(pin.description.as_deref(), Some("Too short"));
}

fn date(month: u32, day: u32) -> DateEvent {
    DateEvent::new(2024, month, day).unwrap()
}
fn time(h: u8, m: u8) -> TimeOfDay {
    TimeOfDay::new(h, m).unwrap()
}
fn calendar() -> DatePicker {
    DatePicker::new()
        .locale(
            CalendarLocale::new(
                [
                    "Januar",
                    "Februar",
                    "März",
                    "April",
                    "Mai",
                    "Juni",
                    "Juli",
                    "August",
                    "September",
                    "Oktober",
                    "November",
                    "Dezember",
                ],
                ["So", "Mo", "Di", "Mi", "Do", "Fr", "Sa"],
            )
            .week_start(Weekday::Monday),
        )
        .disabled_day(|d| d.day == 28 || matches!(d.weekday(), Weekday::Sunday | Weekday::Saturday))
        .min_date(date(2, 26))
        .max_date(date(3, 5))
}

struct Schedule;
enum Change {
    Date(DateEvent),
    Range(DateRangeEvent),
    Time(TimeOfDay),
}

impl Component for Schedule {
    type Message = Change;
    type State = (DateEvent, DateEvent, DateEvent, TimeOfDay);
    type Properties = ();
    fn create_state(&self, _: &()) -> Self::State {
        (date(2, 27), date(2, 26), date(2, 29), time(9, 0))
    }
    fn update(&mut self, msg: Change, ctx: &mut Context<Self>) -> Update {
        match msg {
            Change::Date(d) => ctx.state.0 = d,
            Change::Range(r) => {
                ctx.state.1 = r.start;
                ctx.state.2 = r.end;
            }
            Change::Time(t) => ctx.state.3 = t,
        }
        Update::render()
    }
    fn view(&self, ctx: &Context<Self>) -> Element {
        VStack::new()
            .child(
                calendar()
                    .date(ctx.state.0)
                    .focus_key("date")
                    .on_select(ctx.link().callback(Change::Date)),
            )
            .child(
                DateRangePicker::new()
                    .calendar(calendar().border(true).focus_key("booking"))
                    .start(ctx.state.1)
                    .end(ctx.state.2)
                    .on_change(ctx.link().callback(Change::Range)),
            )
            .child(
                TimePicker::new()
                    .value(ctx.state.3)
                    .step(15)
                    .min(time(9, 0))
                    .max(time(10, 30))
                    .disabled_time(|t| t == time(9, 15))
                    .focus_key("clock")
                    .on_change(ctx.link().callback(Change::Time)),
            )
            .into()
    }
}

#[test]
fn calendar_skips_disabled_days_and_range_and_time_enforce_limits() {
    assert!(DateEvent::new(2023, 2, 29).is_none());
    assert!(TimeOfDay::new(24, 0).is_none());
    let mut app = TestBackend::new(Schedule);
    app.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 65,
        h: 36,
    });
    app.render();
    assert!(app.focus_key(&Key::from("date")));
    assert!(
        app.capture_frame()
            .plain_text()
            .contains("Mo Di Mi Do Fr Sa So")
    );
    press(&mut app, KeyCode::Right);
    assert_eq!(app.state().0, date(2, 29));
    press(&mut app, KeyCode::Right);
    assert_eq!(app.state().0, date(3, 1));
    press(&mut app, KeyCode::Right);
    assert_eq!(app.state().0, date(3, 4));
    press(&mut app, KeyCode::End);
    press(&mut app, KeyCode::Right);
    assert_eq!(app.state().0, date(3, 5));
    assert!(app.focus_key(&Key::from("booking:start")));
    press(&mut app, KeyCode::End);
    press(&mut app, KeyCode::Right);
    assert_eq!(app.state().1, date(2, 29));
    app.focus_next();
    assert_eq!(app.focused_key(), Some(&Key::from("booking:end")));
    press(&mut app, KeyCode::Left);
    assert_eq!(app.state().2, date(2, 29));
    app.focus_next();
    assert_eq!(app.focused_key(), Some(&Key::from("clock")));
    press(&mut app, KeyCode::Up);
    assert_eq!(app.state().3, time(9, 30));
    press(&mut app, KeyCode::PageUp);
    press(&mut app, KeyCode::Up);
    assert_eq!(app.state().3, time(10, 30));
    press(&mut app, KeyCode::Home);
    assert_eq!(app.state().3, time(9, 0));
}

#[test]
fn disabled_days_are_inert_and_selected_day_is_exposed() {
    let mut app =
        AutomationSession::new(Schedule, AutomationOptions::default().viewport(65, 36)).unwrap();
    let day = |name: &str| {
        let node = app
            .snapshot()
            .semantics
            .nodes()
            .find(|n| n.name.as_deref() == Some(name))
            .unwrap();
        (node.enabled, node.selected, node.bounds)
    };
    assert_eq!(day("27 Februar 2024").1, Some(true));
    assert!(!day("28 Februar 2024").0);
    let target = day("29 Februar 2024").2;
    app.execute(AutomationStep::click(Selector::point(
        target.x as u16,
        target.y as u16,
    )))
    .unwrap();
    assert_eq!(
        app.snapshot()
            .semantics
            .nodes()
            .find(|n| n.name.as_deref() == Some("29 Februar 2024"))
            .unwrap()
            .selected,
        Some(true)
    );
}

#[test]
fn remote_rules_watch_only_declared_dependencies() {
    let mut form = FormState::new()
        .field("team", "one")
        .field("user", "sam")
        .field("notes", "")
        .require_async("user", true)
        .async_dependencies("user", ["team"]);
    assert!(form.needs_validation("user"));
    let first = form.begin_validation("user").unwrap();
    assert!(!form.needs_validation("user"));
    form.set_value("notes", "Draft");
    assert!(form.finish_validation(first, Ok(())) && form.is_valid());
    let outdated = form.begin_validation("user").unwrap();
    form.set_value("team", "two");
    assert!(form.needs_validation("user") && !form.is_valid());
    assert!(!form.finish_validation(outdated, Ok(())));
    let last = form.begin_validation("user").unwrap();
    assert!(form.finish_validation(last, Err(failure("Already taken"))));
    form.touch("user");
    assert_eq!(form.visible_error("user"), Some(failure("Already taken")));
}

struct WideLabels;

impl Component for WideLabels {
    type State = DateEvent;
    type Properties = ();
    type Message = DateEvent;

    fn create_state(&self, _: &()) -> DateEvent {
        date(2, 29)
    }
    fn update(&mut self, day: DateEvent, ctx: &mut Context<Self>) -> Update {
        ctx.state = day;
        Update::render()
    }
    fn view(&self, ctx: &Context<Self>) -> Element {
        DatePicker::new()
            .date(ctx.state)
            .width(Length::Px(29))
            .border(true)
            .locale(
                CalendarLocale::new(
                    ["月の名前がとても長い"; 12],
                    [
                        "日曜日",
                        "月曜日",
                        "火曜日",
                        "水曜日",
                        "木曜日",
                        "金曜日",
                        "土曜日",
                    ],
                )
                .week_start(Weekday::Monday),
            )
            .on_select(ctx.link().callback(|day| day))
            .into()
    }
}

#[test]
fn wide_labels_keep_days_aligned_and_visible_with_an_explicit_width() {
    let app =
        AutomationSession::new(WideLabels, AutomationOptions::default().viewport(29, 15)).unwrap();
    let snap = app.snapshot();
    let cells: Vec<_> = snap
        .semantics
        .nodes()
        .filter(|n| n.selected.is_some())
        .collect();
    assert_eq!(cells.len(), 29);
    for cell in &cells {
        assert!(
            cell.in_view && cell.bounds == cell.clipped_bounds,
            "{cell:?}"
        );
        assert_eq!(cell.bounds.w, 3);
    }
    let first = cells.first().unwrap().bounds;
    let leap = cells.last().unwrap().bounds;
    assert_eq!(first.x, leap.x);
    assert_eq!(leap.y - first.y, 4);
    assert_eq!(
        first.x, 13,
        "February 2024 starts in the fourth column with a Monday week start"
    );
}

/// Everything a screen reader reads from the control inside one field.
fn labelled(control: impl Into<Element>, role: SemanticRole) -> (String, String, String) {
    let control = control.into();
    let app = AutomationSession::new(
        tui_lipan::Mockup::new(move || {
            Field::new("Label")
                .error(Some("Try again"))
                .child(control.clone().automation_id("control"))
                .into()
        }),
        AutomationOptions::default().viewport(60, 30),
    )
    .unwrap();
    let tree = &app.snapshot().semantics;
    let node = tree
        .nodes()
        .find(|n| {
            n.automation_id
                .as_ref()
                .is_some_and(|id| id.as_ref() == "control")
        })
        .unwrap();
    assert_eq!(node.role, role);
    assert!(node.invalid, "{role:?} should be invalid");
    (
        node.name.clone().unwrap_or_default(),
        node.description.clone().unwrap_or_default(),
        node.value
            .as_ref()
            .and_then(|v| v.text.clone())
            .unwrap_or_default(),
    )
}

#[test]
fn field_label_and_error_reach_every_control_beside_its_value() {
    let towns = || [Choice::new("a", "Paris"), Choice::new("b", "Rome")];
    let picker = || {
        calendar()
            .date(date(2, 27))
            .on_select(Callback::new(|_| {}))
    };
    let cases: [(Element, SemanticRole, &str); 8] = [
        (
            Select::new().choices(towns()).selected(Some(1)).into(),
            SemanticRole::ComboBox,
            "Rome",
        ),
        (
            ComboBox::new()
                .choices(towns())
                .placeholder("Town")
                .selected_id(tui_lipan::ItemId::from("a"))
                .into(),
            SemanticRole::ComboBox,
            "Paris",
        ),
        (
            Radio::choices(towns()).selected(Some(0)).into(),
            SemanticRole::RadioGroup,
            "",
        ),
        (
            NumberInput::new(4.0)
                .on_change(Callback::new(|_| {}))
                .into(),
            SemanticRole::SpinButton,
            "4",
        ),
        (
            TimePicker::new().value(time(9, 30)).into(),
            SemanticRole::Group,
            "09:30",
        ),
        (picker().into(), SemanticRole::Group, "27 Februar 2024"),
        (
            DateRangePicker::new()
                .calendar(calendar())
                .start(date(2, 27))
                .end(date(3, 1))
                .into(),
            SemanticRole::Group,
            "27 Februar 2024 – 1 März 2024",
        ),
        (
            tui_lipan::child(|| tui_lipan::Mockup::new(|| TimePicker::new().into()), ()),
            // The component is a labelled group. Its content reports the value.
            SemanticRole::Group,
            "",
        ),
    ];
    for (control, role, value) in cases {
        assert_eq!(
            labelled(control, role),
            ("Label".into(), "Try again".into(), value.into())
        );
    }
    let day = |day| {
        let mut date = date(2, 1);
        date.day = day;
        date
    };
    let past_the_end = DateRangePicker::new()
        .calendar(calendar())
        .start(day(0))
        .end(day(31));
    assert_eq!(
        labelled(past_the_end, SemanticRole::Group).2,
        "1 Februar 2024 – 29 Februar 2024"
    );
    let named = Element::from(TimePicker::new()).semantic_name("Doors open");
    assert_eq!(labelled(named, SemanticRole::Group).0, "Doors open");
}

#[test]
fn field_label_and_error_reach_a_control_inside_a_wrapper() {
    let towns = || {
        Select::new()
            .choices([Choice::new("a", "Paris")])
            .selected(Some(0))
    };
    let read = |control: Element| {
        let app = AutomationSession::new(
            tui_lipan::Mockup::new(move || {
                Field::new("Label")
                    .error(Some("Try again"))
                    .child(control.clone())
                    .into()
            }),
            AutomationOptions::default().viewport(60, 30),
        )
        .unwrap();
        let tree = &app.snapshot().semantics;
        let invalid: Vec<_> = tree.nodes().filter(|n| n.invalid).collect();
        assert_eq!(invalid.len(), 1, "{invalid:?}");
        let node = invalid[0];
        assert_eq!(node.description.as_deref(), Some("Try again"));
        (node.role, node.name.clone().unwrap_or_default())
    };
    let named = |name: &'static str| (SemanticRole::ComboBox, name.to_owned());
    assert_eq!(
        read(ThemeProvider::new(Theme::default()).child(towns()).into()),
        named("Label")
    );
    assert_eq!(read(Memo::new(1).build(towns)), named("Label"));
    assert_eq!(
        read(Memo::new(1).build(move || Element::from(towns()).semantic_name("Town"))),
        named("Town")
    );
    assert_eq!(
        read(tui_lipan::child(
            || tui_lipan::Mockup::new(|| Input::new("a").into()),
            ()
        )),
        (SemanticRole::TextBox, "Label".to_owned())
    );
}

#[test]
fn a_field_group_has_the_label_unless_one_control_takes_it() {
    let town = || Select::new().options(["Paris"]).selected(Some(0));
    let card = HStack::new().child(Input::new("a")).child(Input::new("b"));
    let component =
        |view: fn() -> Element| tui_lipan::child(move || tui_lipan::Mockup::new(view), ());
    let field = |control: Element| Element::from(Field::new("Label").child(control));
    let named = Element::from(town()).semantic_name("Town");
    let combo = ComboBox::new().choices([Choice::new("a", "Paris")]);
    let drop = || DropTarget::new().on_drop(Callback::new(|_| ()));
    let clickable = MouseRegion::new()
        .on_click(Callback::new(|_| ()))
        .child(Button::new("Open"));
    for (field, name) in [
        (field(Input::new("a").into()), None),
        (field(town().into()), None),
        (field(combo.into()), None),
        (field(Frame::new().child(town()).into()), None),
        (
            field(ThemeProvider::new(Theme::default()).child(town()).into()),
            None,
        ),
        (field(Memo::new(1).build(town)), None),
        (field(component(|| Input::new("a").into())), None),
        (field(town().into()).semantic_name("Trip"), Some("Trip")),
        // The area a pointer acts on has the label, and only there.
        (field(drop().child(Text::new("here")).into()), None),
        (field(drop().child(Input::new("a")).into()), None),
        (field(clickable.into()), None),
        // The control goes by another name.
        (field(named.clone()), Some("Label")),
        (
            field(Memo::new(1).build(move || named.clone())),
            Some("Label"),
        ),
        // Several controls share the label.
        (field(card.into()), Some("Label")),
        (
            field(Radio::choices([Choice::new("a", "Paris"), Choice::new("b", "Rome")]).into()),
            Some("Label"),
        ),
        (field(TimePicker::new().into()), Some("Label")),
        (field(component(|| TimePicker::new().into())), Some("Label")),
    ] {
        let view = field.automation_id("field");
        let app = AutomationSession::new(
            tui_lipan::Mockup::new(move || view.clone()),
            AutomationOptions::default().viewport(40, 16),
        )
        .unwrap();
        let group = app.discover(&Selector::id("field"));
        assert_eq!(group[0].role, SemanticRole::Group);
        assert_eq!(
            group[0].name.as_deref(),
            name,
            "{:#?}",
            app.snapshot().semantics
        );
        // The label is never lost, nor said twice.
        if name.is_none() {
            let nodes = app.snapshot().semantics.nodes();
            let labelled = nodes.filter(|node| node.name.as_deref() == Some("Label"));
            let own = labelled.filter(|node| node.role != SemanticRole::Text);
            assert!(own.count() <= 1);
        }
        let label = Selector::text_contains("Label");
        assert!(name == Some("Trip") || app.discover(&label).len() > 1);
    }
}

/// What an update announces: live texts that are new, renamed or were not live before.
fn announced(old: &SemanticTree, new: &SemanticTree) -> Vec<String> {
    let known = |node: &SemanticNode| {
        let old = old.node(node.id);
        old.is_some_and(|old| old.name == node.name && old.live == node.live)
    };
    let live = new.nodes().filter(|node| node.live != SemanticLive::Off);
    live.filter(|node| !known(node))
        .filter_map(|node| node.name.clone())
        .collect()
}

/// Rebuilds its view around the current error. F1 clears it and other function keys set one.
struct Rejecting(fn(Option<&'static str>) -> Element);

impl Component for Rejecting {
    type Message = ();
    type Properties = ();
    type State = Option<&'static str>;

    fn create_state(&self, _: &()) -> Self::State {
        None
    }
    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        ctx.state = match key.code {
            KeyCode::F(1) => None,
            KeyCode::F(2) => Some("Required"),
            KeyCode::F(3) => Some("Too short"),
            _ => return KeyUpdate::unhandled(Update::none()),
        };
        KeyUpdate::handled(Update::render())
    }
    fn update(&mut self, (): (), _: &mut Context<Self>) -> Update {
        Update::none()
    }
    fn view(&self, ctx: &Context<Self>) -> Element {
        let save = Button::new("Save").on_click(Callback::new(|_| {}));
        VStack::new()
            .child((self.0)(ctx.state))
            .child(save.automation_id("save"))
            .into()
    }
}

#[test]
fn an_error_is_announced_once_when_it_appears_or_changes() {
    fn input() -> Input {
        Input::new("a").on_change(Callback::new(|_| {}))
    }
    fn field(error: Option<&'static str>, control: impl Into<Element>) -> Element {
        Field::new("Label").error(error).child(control).into()
    }
    let views: [fn(Option<&'static str>) -> Element; 6] = [
        |error| input().error(error).into(),
        |error| field(error, input()),
        |error| {
            let field = Field::new("Label").error(error).reserve_error_row(true);
            field.child(input()).help(Text::new("Help")).into()
        },
        // The field and the input inside the frame both show the error.
        |error| field(error, Frame::new().child(input().error(error))),
        |error| field(error, Select::new().options(["Paris"]).selected(Some(0))),
        // The buttons inside take the focus.
        |error| field(error, TimePicker::new().on_change(Callback::new(|_| {}))),
    ];
    for (index, view) in views.into_iter().enumerate() {
        let options = AutomationOptions::default().viewport(40, 12);
        let mut app = AutomationSession::new(Rejecting(view), options).unwrap();
        let mut run = |script: &str| {
            let before = app.snapshot().semantics.clone();
            app.execute_script(script).unwrap();
            let after = &app.snapshot().semantics;
            let described = after.nodes().filter_map(|node| node.description.clone());
            let on_save = after.nodes().any(|node| {
                node.focused
                    && node
                        .automation_id
                        .as_ref()
                        .is_some_and(|id| id.as_ref() == "save")
            });
            let described = described.collect::<Vec<_>>();
            (announced(&before, after), described, on_save)
        };
        for in_control in [false, true] {
            assert!(run("focus:#save").2);
            if in_control {
                assert!(!run("key:shift+tab").2);
            }
            for (step, says, error) in [
                ("key:f2", Some("Required"), Some("Required")),
                ("key:f2", None, Some("Required")),
                ("key:f3", Some("Too short"), Some("Too short")),
                ("key:f1", None, None),
                ("key:f2", Some("Required"), Some("Required")),
                // Moving the focus does not repeat it.
                ("focus:#save", None, Some("Required")),
                ("key:shift+tab", None, Some("Required")),
                ("key:f1", None, None),
            ] {
                let expected = [says, error].map(|text| text.into_iter().collect::<Vec<_>>());
                let (said, described, _) = run(step);
                let context = format!("view {index}, focus inside: {in_control}, {step}");
                assert_eq!([said, described], expected, "{context}");
            }
        }
    }
}

/// A town picker with a choice and an open popup.
fn town_pickers(open: bool) -> [Element; 2] {
    let towns = [Choice::new("a", "Paris"), Choice::new("b", "Rome")];
    [
        Select::new()
            .choices(towns.clone())
            .selected(Some(0))
            .placeholder("Town")
            .expanded(open)
            .on_toggle(Callback::new(|_| {}))
            .into(),
        ComboBox::new()
            .choices(towns)
            .selected_id(tui_lipan::ItemId::from("a"))
            .placeholder("Town")
            .open(open)
            .into(),
    ]
}

/// Role and name of every named node, without the options.
fn names(view: Element) -> Vec<(SemanticRole, String)> {
    let app = AutomationSession::new(
        tui_lipan::Mockup::new(move || view.clone()),
        AutomationOptions::default().viewport(40, 16),
    )
    .unwrap();
    let nodes = app.snapshot().semantics.nodes();
    nodes
        .filter(|n| n.role != SemanticRole::ListItem)
        .filter_map(|n| Some((n.role, n.name.clone()?)))
        .collect()
}

struct TownForm;

#[derive(Default)]
struct Towns {
    pick: Option<usize>,
    open: bool,
}

enum TownMsg {
    Pick(usize),
    Open(bool),
}

impl Component for TownForm {
    type Message = TownMsg;
    type Properties = ();
    type State = Towns;

    fn create_state(&self, _: &()) -> Towns {
        Towns::default()
    }

    fn update(&mut self, msg: TownMsg, ctx: &mut Context<Self>) -> Update {
        match msg {
            TownMsg::Pick(index) => ctx.state.pick = Some(index),
            TownMsg::Open(open) => ctx.state.open = open,
        }
        Update::render()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        Select::new()
            .options(["Paris", "Rome"])
            .selected(ctx.state.pick)
            .placeholder("Town")
            .expanded(ctx.state.open)
            .on_select(ctx.link().callback(|e: SelectEvent| TownMsg::Pick(e.index)))
            .on_toggle(ctx.link().callback(TownMsg::Open))
            .into()
    }
}

#[test]
fn a_select_is_one_control_whose_name_outlives_the_choice() {
    let mut app =
        AutomationSession::new(TownForm, AutomationOptions::default().viewport(30, 12)).unwrap();
    let town = || Selector::role(SemanticRole::ComboBox).name("Town");
    let check = |app: &AutomationSession<TownForm>, value: Option<&str>, open: bool| {
        let tree = &app.snapshot().semantics;
        let select = tree
            .nodes()
            .find(|n| n.role == SemanticRole::ComboBox)
            .unwrap();
        assert_eq!(select.name.as_deref(), Some("Town"));
        let chosen = select.value.as_ref().and_then(|v| v.text.as_deref());
        assert_eq!(chosen, value);
        assert_eq!(select.expanded, Some(open));
        // No trigger button repeats the name or the choice.
        assert!(tree.nodes().all(|n| n.role != SemanticRole::Button));
    };
    check(&app, None, false);
    app.execute(AutomationStep::focus(town())).unwrap();
    assert!(app.discover(&town())[0].actionable);
    app.execute_script("key:down").unwrap();
    check(&app, Some("Paris"), false);
    let focused = app.snapshot().semantics.nodes().filter(|n| n.focused);
    assert_eq!(
        focused.map(|n| n.role).collect::<Vec<_>>(),
        [SemanticRole::ComboBox]
    );

    app.execute(AutomationStep::click(town())).unwrap();
    check(&app, Some("Paris"), true);
    let list = Selector::role(SemanticRole::List).name("Town");
    assert_eq!(app.discover(&list).len(), 1);
    app.execute(AutomationStep::click(town())).unwrap();
    check(&app, Some("Paris"), false);
}

#[test]
fn an_open_list_takes_the_name_its_control_ends_up_with() {
    let field = |child: Element| -> Element { Field::new("Label").child(child).into() };
    let framed = |child: Element| -> Element { Frame::new().child(child).into() };
    // The popup is held back while its control is out of view, and stays below the control.
    let below = |child: Element| -> Element {
        let gap = Spacer::new().height(Length::Px(20));
        VStack::new().child(gap).child(child).into()
    };
    let [select, combo] = town_pickers(true);
    let list = [SemanticRole::ComboBox, SemanticRole::List];
    // Focus goes to the text field of a combo box, so it is named too.
    let query = [
        SemanticRole::ComboBox,
        SemanticRole::TextBox,
        SemanticRole::List,
    ];
    for (picker, parts) in [(select, &list[..]), (combo, &query)] {
        let own = || picker.clone().semantic_name("Home town");
        for (view, name) in [
            (picker.clone(), "Town"),
            (own(), "Home town"),
            (field(picker.clone()), "Label"),
            (field(framed(picker.clone())), "Label"),
            (field(framed(own())), "Home town"),
            (below(field(picker.clone())), "Label"),
            (Modal::new().child(field(picker.clone())).into(), "Label"),
        ] {
            let mut named = names(view);
            named.retain(|(role, _)| !matches!(role, SemanticRole::Text | SemanticRole::Group));
            let expected: Vec<_> = parts.iter().map(|role| (*role, name.to_owned())).collect();
            assert_eq!(named, expected);
        }
    }
    let titled = Select::new()
        .options(["Paris"])
        .list_title("Towns")
        .expanded(true);
    let list = names(field(titled.into())).pop();
    assert_eq!(list, Some((SemanticRole::List, "Towns".to_owned())));
}

#[test]
fn a_sensitive_picker_withholds_its_choice() {
    for picker in town_pickers(false) {
        let tip = Tooltip::new("Paris, since May").child(picker.sensitive_value(true));
        let app = AutomationSession::new(
            tui_lipan::Mockup::new(move || tip.clone().into()),
            AutomationOptions::default().viewport(40, 6),
        )
        .unwrap();
        let tree = format!("{:?}", app.snapshot().semantics);
        assert!(tree.contains("Town") && !tree.contains("Paris"), "{tree}");
    }
}

#[test]
fn options_keep_their_name_apart_from_details_and_report_the_choice() {
    let rooms = || {
        [
            Choice::new("a", "Atrium"),
            Choice::new("b", "Attic").description("Stairs only"),
        ]
    };
    let app = AutomationSession::new(
        tui_lipan::Mockup::new(move || {
            Form::new()
                .name("Booking")
                .child(Radio::choices(rooms()).selected(Some(1)))
                .child(
                    Select::new()
                        .choices(rooms())
                        .selected(Some(1))
                        .expanded(true),
                )
                .into()
        }),
        AutomationOptions::default().viewport(40, 16),
    )
    .unwrap();
    let tree = &app.snapshot().semantics;
    for role in [SemanticRole::Radio, SemanticRole::ListItem] {
        let options: Vec<_> = tree
            .nodes()
            .filter(|n| n.role == role)
            .map(|n| (n.name.as_deref(), n.description.as_deref(), n.selected))
            .collect();
        assert_eq!(
            options,
            [
                (Some("Atrium"), None, Some(false)),
                (Some("Attic"), Some("Stairs only"), Some(true)),
            ],
            "{role:?}"
        );
    }
    assert!(
        tree.nodes()
            .any(|n| n.role == SemanticRole::Group && n.name.as_deref() == Some("Booking"))
    );
}

#[test]
fn a_rejected_number_is_announced_as_invalid_until_cancelled() {
    let mut app =
        AutomationSession::new(Editor, AutomationOptions::default().viewport(36, 18)).unwrap();
    let mut rate = |script: &str| {
        app.execute_script(script).unwrap();
        let tree = &app.snapshot().semantics;
        let node = tree
            .nodes()
            .find(|n| n.role == SemanticRole::SpinButton && n.name.as_deref() == Some("Rate"))
            .unwrap();
        (node.invalid, node.description.clone())
    };
    assert_eq!(rate("key:tab"), (false, None));
    assert_eq!(rate("type:9"), (false, None));
    assert_eq!(
        rate("key:enter"),
        (true, Some("Enter a number in range".into()))
    );
    assert_eq!(rate("key:esc"), (false, None));
}

fn number_node(control: impl Into<Element>) -> SemanticNode {
    let control = control.into();
    let app = AutomationSession::new(
        tui_lipan::Mockup::new(move || Field::new("Rate").child(control.clone()).into()),
        AutomationOptions::default().viewport(30, 4),
    )
    .unwrap();
    let tree = &app.snapshot().semantics;
    tree.nodes().find(|n| n.value.is_some()).unwrap().clone()
}

#[test]
fn a_number_input_reports_its_committed_value_limits_and_step() {
    let number = |value: Option<f64>| {
        NumberInput::new(value)
            .step(0.5)
            .on_change(Callback::new(|_| {}))
    };
    let cases = [
        (
            number(Some(4.0)).min(0.0).max(10.0).draft("99"),
            [Some(4.0), Some(0.0), Some(10.0), Some(0.5)],
        ),
        (
            number(Some(4.0)).min(0.0),
            [Some(4.0), Some(0.0), None, Some(0.5)],
        ),
        (
            number(Some(4.0)).max(10.0),
            [Some(4.0), None, Some(10.0), Some(0.5)],
        ),
        (number(Some(4.0)), [Some(4.0), None, None, Some(0.5)]),
        (
            number(None).min(0.0).max(10.0),
            [None, Some(0.0), Some(10.0), Some(0.5)],
        ),
        // No value satisfies these limits, so there is nothing to step between.
        (
            number(Some(4.0)).min(10.0).max(0.0),
            [Some(4.0), None, None, None],
        ),
    ];
    for (input, expected) in cases {
        let node = number_node(input);
        assert_eq!(node.role, SemanticRole::SpinButton);
        let range = node.range.unwrap();
        assert_eq!([range.value, range.min, range.max, range.step], expected);
        for step in [SemanticAction::Increment, SemanticAction::Decrement] {
            assert_eq!(node.actions.contains(&step), expected[3].is_some());
        }
    }

    let bounded = || number(Some(4.0)).min(0.0).max(10.0);
    let sensitive = number_node(Element::from(bounded()).sensitive_value(true));
    let masked = number_node(bounded().input(Input::new("").mask(Some('*'))));
    for (node, role) in [
        (&sensitive, SemanticRole::SpinButton),
        (&masked, SemanticRole::TextBox),
    ] {
        assert_eq!((node.role, node.range), (role, None));
        assert_eq!(node.value.as_ref().unwrap().text, None);
    }

    for inert in [
        NumberInput::new(4.0),
        bounded().input(Input::new("").read_only(true)),
        bounded().disabled(true),
        bounded().focusable(false),
    ] {
        let node = number_node(inert);
        assert!(node.range.is_some());
        assert!(!node.actions.contains(&SemanticAction::Increment));
        assert!(!node.actions.contains(&SemanticAction::Decrement));
    }
}

struct Stepper {
    draft: &'static str,
    log: Rc<RefCell<Vec<String>>>,
}

impl Component for Stepper {
    type Message = NumberInputEvent;
    type Properties = ();
    type State = NumberInputState;

    fn create_state(&self, _: &()) -> NumberInputState {
        NumberInputState::new(4.0)
    }
    fn init(&mut self, ctx: &mut Context<Self>) -> Update {
        ctx.request_focus("number");
        Update::none()
    }
    fn update(&mut self, event: NumberInputEvent, ctx: &mut Context<Self>) -> Update {
        self.log.borrow_mut().push(format!("{event:?}"));
        ctx.state.apply(&event);
        Update::render()
    }
    fn view(&self, ctx: &Context<Self>) -> Element {
        let mut number = NumberInput::bound(&ctx.state);
        if self.log.borrow().is_empty() {
            number = number.draft(self.draft);
        }
        number
            .max(5.0)
            .on_change(ctx.link().callback(|event| event))
            .key("number")
    }
}

/// The events one host request produces, and the control afterwards.
fn number_events(
    draft: &'static str,
    request: impl FnOnce(&SemanticNode) -> HostEvent,
) -> (Vec<String>, SemanticNode) {
    let log = Rc::new(RefCell::new(Vec::new()));
    let cell = PixelSize {
        width: 10,
        height: 20,
    };
    let stepper = Stepper {
        draft,
        log: log.clone(),
    };
    let mut app =
        HostedApp::new(App::new(), stepper, (), HostProfile::new(20, 3, cell), ()).unwrap();
    let pump = |app: &mut HostedApp<Stepper>| {
        while app.advance().unwrap() == Wait::Now {
            if let Some(frame) = app.frame().unwrap() {
                let generation = frame.generation;
                app.presented(generation, PresentOutcome::Presented);
            }
        }
    };
    let control = |app: &HostedApp<Stepper>| {
        let tree = app.semantics();
        tree.nodes()
            .find(|n| n.role == SemanticRole::SpinButton)
            .unwrap()
            .clone()
    };
    pump(&mut app);
    let node = control(&app);
    app.dispatch(request(&node));
    pump(&mut app);
    let node = control(&app);
    let events = log.borrow().clone();
    (events, node)
}

#[test]
fn stepping_a_number_through_its_semantics_matches_the_arrow_keys() {
    // Inside the limits, at one, past one, and with text that is not a number.
    for draft in ["3", "5", "9", "abc"] {
        for (key, action) in [
            (KeyCode::Up, HostSemanticActionKind::Increment),
            (KeyCode::Down, HostSemanticActionKind::Decrement),
        ] {
            let pressed =
                number_events(draft, |_| HostEvent::Key(KeyEvent::new(key, KeyMods::NONE)));
            let stepped = number_events(draft, |node| {
                HostEvent::SemanticAction(HostSemanticAction::new(node.id, action))
            });
            assert_eq!(pressed.0.len(), 1, "{draft} {key:?}");
            assert_eq!(pressed.0, stepped.0);
        }
    }
}

#[test]
fn a_number_input_accepts_text_and_numbers_from_assistive_technology() {
    let after = |action| {
        let (events, node) = number_events("4", |node| {
            HostEvent::SemanticAction(HostSemanticAction::new(node.id, action))
        });
        assert_eq!(events.len(), 1);
        let text = node.value.unwrap().text.unwrap();
        (text, node.range.unwrap().value, node.invalid)
    };
    // Text stays a draft, as when typing. A number is committed, as with Enter.
    let text = HostSemanticActionKind::SetTextValue("2".into());
    assert_eq!(after(text), ("2".into(), Some(4.0), false));
    let number = HostSemanticActionKind::SetNumericValue;
    assert_eq!(after(number(2.5)), ("2.5".into(), Some(2.5), false));
    assert_eq!(after(number(9.0)), ("9".into(), Some(4.0), true));
}
