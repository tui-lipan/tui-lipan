//! Rebuild a mounted control without changing its key. Count observable work
//! such as callbacks and predicate visits, independent of frame timings.
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use tui_lipan::core::event::{MouseButton, MouseKind};
use tui_lipan::prelude::*;
use tui_lipan::{
    Choice, DragOverEvent, FormState, NumberInputState, TestBackend, TimeOfDay, Validator,
};

struct Control<F>(F);

impl<F: Fn(bool) -> Element + 'static> Component for Control<F> {
    type State = bool;
    type Message = ();
    type Properties = ();

    fn create_state(&self, _: &()) -> bool {
        false
    }

    fn update(&mut self, (): (), ctx: &mut Context<Self>) -> Update {
        ctx.state = !ctx.state;
        Update::full()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        (self.0)(ctx.state)
    }
}

fn mount(view: impl Fn(bool) -> Element + 'static) -> TestBackend<impl Component<Message = ()>> {
    let mut app = TestBackend::new(Control(view));
    app.render();
    if app.focused().is_none() {
        app.focus_next();
        app.render();
    }
    app
}

fn swap(app: &mut TestBackend<impl Component<Message = ()>>) {
    app.dispatch(()).unwrap();
}

fn press(app: &mut TestBackend<impl Component>, code: KeyCode) {
    assert!(
        app.send_key(KeyEvent::new(code, KeyMods::NONE)).unwrap(),
        "{code:?}"
    );
}

fn capture<T: 'static>() -> (Callback<T>, Rc<RefCell<Vec<T>>>) {
    let events = Rc::new(RefCell::new(Vec::new()));
    let out = events.clone();
    (
        Callback::new(move |event| out.borrow_mut().push(event)),
        events,
    )
}

#[test]
fn replacing_a_focused_recorder_dispatches_each_key_only_to_the_current_handler() {
    let (record, events) = capture();
    let mut app = mount(move |changed| {
        let record = record.clone();
        KeyCapture::new()
            .on_key(KeyHandler::new(move |key| {
                record.emit((changed, key.code));
                true
            }))
            .key("capture")
    });
    press(&mut app, KeyCode::Tab);
    swap(&mut app);
    press(&mut app, KeyCode::Tab);
    press(&mut app, KeyCode::Enter);
    assert_eq!(
        *events.borrow(),
        [
            (false, KeyCode::Tab),
            (true, KeyCode::Tab),
            (true, KeyCode::Enter)
        ]
    );
}

#[test]
fn changing_a_link_destination_preserves_the_shared_label_and_focus() {
    let label: Arc<str> = "Résumé".into();
    let visible = label.clone();
    let (activate, links) = capture();
    let mut app = mount(move |changed| {
        Hyperlink::new(visible.clone())
            .focusable(true)
            .href(if changed { "new" } else { "old" })
            .on_activate(activate.clone())
            .key("link")
    });
    press(&mut app, KeyCode::Enter);
    swap(&mut app);
    press(&mut app, KeyCode::Char(' '));
    let links = links.borrow();
    assert_eq!(
        links.iter().map(|e| e.href.as_deref()).collect::<Vec<_>>(),
        [Some("old"), Some("new")]
    );
    assert!(links.iter().all(|e| Arc::ptr_eq(&label, &e.label)));
}

#[test]
fn inserting_into_a_large_input_reports_only_the_delta_to_edit_observers() {
    let (edit, edits) = capture();
    let text: Arc<str> = "abc".repeat(4096).into();
    let mut app = mount(move |_| {
        Input::new(text.clone())
            .cursor(4096)
            .on_change(Callback::new(|_| {}))
            .on_edit(edit.clone())
            .into()
    });
    press(&mut app, KeyCode::Char('界'));
    let edits = edits.borrow();
    assert_eq!(edits.len(), 1);
    assert_eq!(
        (
            edits[0].start,
            edits[0].deleted.as_ref(),
            edits[0].inserted.as_ref()
        ),
        (4096, "", "界")
    );
}

#[test]
fn checkbox_emits_one_change_per_toggle_across_rebuilds() {
    let (toggle, events) = capture();
    let mut app = mount(move |checked| {
        Checkbox::new(checked)
            .on_toggle(toggle.clone())
            .key("check")
    });
    for i in 0..8 {
        press(&mut app, KeyCode::Char(' '));
        let events = events.borrow();
        assert_eq!(events.len(), i + 1);
        assert_eq!(events[i].state.is_checked(), i % 2 == 0);
        swap(&mut app);
    }
}

fn options(reversed: bool, beta: impl Into<Arc<str>>) -> [Choice; 3] {
    let mut rows = [
        Choice::new("a", "Alpha"),
        Choice::new("b", beta),
        Choice::new("c", "Charlie"),
    ];
    if reversed {
        rows.reverse();
    }
    rows
}

#[test]
fn reordered_radio_keeps_one_row_per_choice_and_navigates_from_selected_id() {
    let (pick, picks) = capture();
    let label: Arc<str> = "Beta".into();
    let beta = label.clone();
    let mut app = mount(move |reversed| {
        Radio::choices(options(reversed, beta.clone()))
            .selected_id(ItemId::from("a"))
            .focus_key("radio")
            .on_select(pick.clone())
            .into()
    });
    for reversed in [false, true, false, true] {
        assert_eq!(app.focused_key(), Some(&"radio".into()));
        let frame = app.capture_frame().plain_text();
        for name in ["Alpha", "Beta", "Charlie"] {
            assert_eq!(frame.matches(name).count(), 1);
        }
        press(&mut app, if reversed { KeyCode::Up } else { KeyCode::Down });
        let mut picks = picks.borrow_mut();
        assert_eq!(picks.len(), 1);
        let pick = picks.pop().unwrap();
        assert_eq!(pick.id, Some("b".into()));
        assert!(Arc::ptr_eq(&label, &pick.label));
        swap(&mut app);
    }
}

#[test]
fn reordered_multi_select_unchecks_the_same_choice_once_per_toggle() {
    let (change, changes) = capture();
    let mut app = mount(move |reversed| {
        MultiSelect::new()
            .choices(options(reversed, "Beta"))
            .selected_ids(["a".into(), "c".into()])
            .highlighted_id(ItemId::from("a"))
            .on_change(change.clone())
            .into()
    });
    press(&mut app, KeyCode::Char(' '));
    swap(&mut app);
    press(&mut app, KeyCode::Char(' '));
    let changes = changes.borrow();
    assert_eq!(changes.len(), 2);
    assert_eq!(changes[0].selected_indices, [2]);
    assert_eq!(changes[1].selected_indices, [0]);
    assert!(
        changes
            .iter()
            .all(|e| e.selected_ids == ["c".into()].into())
    );
}

#[test]
fn repeated_search_releases_old_choices_and_commits_the_current_match() {
    let (commit, commits) = capture();
    let labels: Rc<RefCell<Vec<_>>> = Rc::default();
    let weak = labels.clone();
    let mut app = mount(move |changed| {
        let label: Arc<str> = if changed { "Beta" } else { "Alpha" }.into();
        weak.borrow_mut().push(Arc::downgrade(&label));
        ComboBox::new()
            .items([label, Arc::from("Other")])
            .open(true)
            .query(if changed { "eta" } else { "pha" })
            .on_commit(commit.clone())
            .into()
    });
    for i in 0..8 {
        press(&mut app, KeyCode::Enter);
        let mut commits = commits.borrow_mut();
        assert_eq!(commits.len(), 1);
        assert_eq!(
            commits.pop().unwrap().value.as_ref(),
            if i % 2 == 0 { "Alpha" } else { "Beta" }
        );
        swap(&mut app);
    }
    // The current tree and a previous frame may still own labels.
    let retained = labels
        .borrow()
        .iter()
        .filter(|l| l.strong_count() > 0)
        .count();
    assert!(retained <= 2, "still holding labels from {retained} views");
}

#[test]
fn drag_uses_the_new_slider_step_with_at_most_one_change_per_sample() {
    let (change, changes) = capture();
    let mut app = mount(move |changed| {
        Slider::new(0.0)
            .show_value(false)
            .step(if changed { 20.0 } else { 5.0 })
            .on_change(change.clone())
            .key("slider")
    });
    app.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 41,
        h: 1,
    });
    app.render();
    for expected in [70., 60.] {
        for (x, kind) in [
            (1, MouseKind::Down(MouseButton::Left)),
            (27, MouseKind::Drag(MouseButton::Left)),
            (27, MouseKind::Up(MouseButton::Left)),
        ] {
            changes.borrow_mut().clear();
            app.send_mouse(MouseEvent {
                x,
                y: 0,
                kind,
                mods: KeyMods::NONE,
            })
            .unwrap();
            let samples = changes.borrow();
            assert!(samples.len() <= 1);
            if matches!(kind, MouseKind::Drag(_)) {
                assert_eq!(*samples, [expected]);
            }
        }
        swap(&mut app);
    }
}

#[test]
fn keyboard_drag_shares_one_payload_and_skips_incompatible_target_predicates() {
    let (over, visits) = capture();
    let (dropped, drops) = capture();
    let checks = Rc::new(Cell::new(0));
    let count = checks.clone();
    let mut app = mount(move |_| {
        let target = |group: &'static str| {
            let count = count.clone();
            DropTarget::new()
                .child(Text::new(group))
                .accept_group(group)
                .can_accept_with(move |_| {
                    assert_eq!(group, "card");
                    count.set(count.get() + 1);
                    true
                })
                .on_drag_over(over.clone())
                .on_drop(dropped.clone())
        };
        VStack::new()
            .child(
                DragSource::new()
                    .focusable(true)
                    .drag_group("card")
                    .child(Text::new("source"))
                    .on_drag_start(|_| Some(Box::new(vec![5_u8; 4096]))),
            )
            .child(target("card"))
            .child(target("file"))
            .child(target("card"))
            .into()
    });
    for key in [KeyCode::Char(' '), KeyCode::Down, KeyCode::Enter] {
        checks.set(0);
        press(&mut app, key);
        // Allow one scan on input and one after a layout change.
        assert!(
            (1..=4).contains(&checks.get()),
            "{key:?} made {} checks",
            checks.get()
        );
    }
    let visits = visits.borrow();
    let drops = drops.borrow();
    assert_eq!(visits.len(), 2);
    assert_eq!(drops.len(), 1);
    assert!(
        visits
            .iter()
            .all(|v: &DragOverEvent| Arc::ptr_eq(&v.payload, &drops[0].payload))
    );
}

#[test]
fn form_submit_stops_at_the_first_invalid_field() {
    let (visit, fields) = capture();
    let mut form = FormState::new();
    for field in ["first", "second", "last"] {
        let visit = visit.clone();
        form = form.field(field, "ok").validator(
            field,
            Validator::new()
                .rule(move |_| {
                    visit.emit(field);
                    Ok(())
                })
                .required("empty"),
        );
    }
    form.set_value("second", "");
    assert!(!form.validate());
    assert_eq!(*fields.borrow(), ["first", "second"]);
    fields.borrow_mut().clear();
    form.set_value("second", "ok");
    assert!(form.validate());
    assert_eq!(*fields.borrow(), ["first", "second", "last"]);
}

#[test]
fn reserving_a_field_error_bounds_child_measurement_during_validation() {
    let calls = Rc::new(Cell::new(0));
    let count = calls.clone();
    let mut app = mount(move |invalid| {
        let count = count.clone();
        Field::new("Name")
            .reserve_error_row(true)
            .error(invalid.then_some("Required"))
            .child(
                CustomWidget::new(|_| {})
                    .measure(move |_, _| {
                        count.set(count.get() + 1);
                        (10, 1)
                    })
                    .key("editor"),
            )
            .into()
    });
    let rect = app.rect_of_key(&"editor".into()).unwrap();
    assert!(calls.get() > 0);
    for invalid in [true, false, true] {
        calls.set(0);
        swap(&mut app);
        assert_eq!(
            app.capture_frame().plain_text().contains("Required"),
            invalid
        );
        assert_eq!(app.rect_of_key(&"editor".into()), Some(rect));
        // Allow separate intrinsic and constrained passes for both axes.
        assert!(calls.get() <= 4, "{} child measurements", calls.get());
    }
}

#[test]
fn a_numeric_draft_reaches_validation_only_once_on_commit() {
    let (check, values) = capture();
    let state = Rc::new(RefCell::new(NumberInputState::new(1.2)));
    let change = Callback::new({
        let state = state.clone();
        move |event| state.borrow_mut().apply(&event)
    });
    let draft = state.clone();
    let mut app = mount(move |_| {
        let check = check.clone();
        NumberInput::bound(&draft.borrow())
            .validator(Validator::new().rule(move |value| {
                check.emit(*value);
                Ok(())
            }))
            .on_change(change.clone())
            .into()
    });
    press(&mut app, KeyCode::Char('3'));
    assert_eq!(state.borrow().draft().text(), "1.23");
    swap(&mut app);
    assert!(values.borrow().is_empty());
    press(&mut app, KeyCode::Enter);
    assert_eq!(*values.borrow(), [1.23]);
    assert_eq!(state.borrow().value(), Some(1.23));
}

#[test]
fn a_date_arrow_searches_at_most_one_extra_month_of_disabled_days() {
    let calls = Rc::new(Cell::new(0));
    let count = calls.clone();
    let today = DateEvent::new(2024, 2, 29).unwrap();
    let calendar: Element = DatePicker::new()
        .date(today)
        .disabled_day(move |date| {
            count.set(count.get() + 1);
            date != today
        })
        .on_select(Callback::new(|_| panic!("disabled day selected")))
        .into();
    let mut app = mount(move |_| calendar.clone());
    calls.set(0);
    press(&mut app, KeyCode::Right);
    assert!(
        (1..=32).contains(&calls.get()),
        "{} predicate calls",
        calls.get()
    );
}

#[test]
fn a_range_builds_one_month_per_endpoint_even_across_a_leap_day() {
    let (visit, days) = capture();
    let mut app = mount(move |changed| {
        let visit = visit.clone();
        let (month, day) = if changed { (3, 1) } else { (2, 29) };
        DateRangePicker::new()
            .calendar(DatePicker::new().day_button(move |date, button| {
                visit.emit(date);
                button
            }))
            .start(DateEvent::new(2024, 2, 28).unwrap())
            .end(DateEvent::new(2024, month, day).unwrap())
            .on_change(Callback::new(|_| {}))
            .into()
    });
    days.borrow_mut().clear();
    app.dispatch(()).unwrap();
    let days = days.borrow();
    assert_eq!(days.len(), 29 + 31);
    assert_eq!(days.iter().filter(|day| day.month == 2).count(), 29);
}

#[test]
fn time_navigation_checks_only_reachable_slots_up_to_the_maximum() {
    let (visit, slots) = capture();
    let time = |m| TimeOfDay::new(9, m).unwrap();
    let picker: Element = TimePicker::new()
        .value(time(0))
        .min(time(0))
        .max(time(50))
        .step(15)
        .disabled_time(move |t| {
            visit.emit(t);
            true
        })
        .on_change(Callback::new(|_| panic!("disabled time selected")))
        .into();
    let mut app = mount(move |_| picker.clone());
    slots.borrow_mut().clear();
    press(&mut app, KeyCode::Right);
    assert_eq!(*slots.borrow(), [time(15), time(30), time(45)]);
}
