//! Run with cargo run --example booking_form. Try "taken" as the booking code.
//! Validation uses a local background check and never sends or saves data.
use tui_lipan::prelude::*;
use tui_lipan::{
    CalendarLocale, CheckboxVariant, DateRangeEvent, FormState, NumberInputEvent, NumberInputState,
    StringValidator, TimeOfDay, ValidationError, ValidationTicket, Validator, Weekday,
};

struct Booking;

struct Details {
    form: FormState,
    guests: NumberInputState,
    start: DateEvent,
    end: DateEvent,
    time: TimeOfDay,
    reminders: CheckboxState,
    saved: bool,
}

enum Msg {
    Edit(&'static str, InputEvent),
    Blur(&'static str),
    Checked(ValidationTicket, bool),
    Guests(NumberInputEvent),
    Dates(DateRangeEvent),
    Time(TimeOfDay),
    Reminders(CheckboxEvent),
    Submit,
    Reset,
}

fn calendar() -> DatePicker {
    let labels = CalendarLocale::new(
        [
            "Styczeń",
            "Luty",
            "Marzec",
            "Kwiecień",
            "Maj",
            "Czerwiec",
            "Lipiec",
            "Sierpień",
            "Wrzesień",
            "Październik",
            "Listopad",
            "Grudzień",
        ],
        ["Nd", "Pn", "Wt", "Śr", "Cz", "Pt", "So"],
    )
    .week_start(Weekday::Monday)
    .navigation_labels("Poprzedni miesiąc", "Następny miesiąc");
    DatePicker::new()
        .locale(labels)
        .border(true)
        .disabled_day(|day| day.weekday() == Weekday::Sunday)
        .selected_style(Style::new().bold().fg(Color::Black).bg(Color::Cyan))
        .weekday_style(Style::new().dim())
        .title_style(Style::new().bold())
}

impl Component for Booking {
    type State = Details;
    type Message = Msg;
    type Properties = ();

    fn create_state(&self, _: &()) -> Details {
        Details {
            form: FormState::new()
                .field("code", "")
                .validator(
                    "code",
                    StringValidator::new()
                        .required("Choose a code")
                        .min_length(3, "Use at least 3 letters"),
                )
                .require_async("code", true)
                .field("confirm", "")
                .cross_validator(
                    "confirm",
                    Validator::new().rule(|form: &FormState| {
                        if form.value("code") == form.value("confirm") {
                            Ok(())
                        } else {
                            Err(ValidationError {
                                message: "Codes must match".into(),
                            })
                        }
                    }),
                ),
            guests: NumberInputState::new(2.0),
            start: DateEvent::new(2028, 2, 28).unwrap(),
            end: DateEvent::new(2028, 3, 3).unwrap(),
            time: TimeOfDay::new(9, 30).unwrap(),
            reminders: CheckboxState::Indeterminate,
            saved: false,
        }
    }

    fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
        let state = &mut ctx.state;
        match msg {
            Msg::Edit(name, event) => {
                if state.form.apply(name, &event) {
                    state.saved = false;
                    if name == "code"
                        && let Some(ticket) = state.form.begin_validation(name)
                    {
                        return Update::render_with_command(ctx.link().command_keyed(
                            "booking-code",
                            TaskPolicy::LatestOnly,
                            move |link| {
                                let available = !event.value.eq_ignore_ascii_case("taken");
                                link.send(Msg::Checked(ticket, available));
                            },
                        ));
                    }
                }
            }
            Msg::Checked(ticket, available) => {
                let result = if available {
                    Ok(())
                } else {
                    Err(ValidationError {
                        message: "Code already in use".into(),
                    })
                };
                if !state.form.finish_validation(ticket, result) {
                    return Update::none();
                }
            }
            Msg::Blur(name) => state.form.touch(name),
            Msg::Guests(event) => {
                state.saved = false;
                state.guests.apply(&event);
            }
            Msg::Dates(range) => {
                state.saved = false;
                state.start = range.start;
                state.end = range.end;
            }
            Msg::Time(time) => {
                state.saved = false;
                state.time = time;
            }
            Msg::Reminders(event) => {
                state.saved = false;
                state.reminders = event.state;
            }
            Msg::Submit => {
                if !state.form.validate()
                    && let Some(key) = state.form.first_invalid()
                {
                    ctx.request_focus(key);
                } else if state.guests.error().is_some() {
                    ctx.request_focus("guests");
                } else {
                    state.form.mark_clean();
                    state.saved = true;
                }
            }
            Msg::Reset => {
                ctx.state = self.create_state(&());
                ctx.request_focus("code");
            }
        }
        Update::render()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let state = &ctx.state;
        let short = ctx.viewport().w < 51;
        let field = |name: &'static str, label: &str| {
            state
                .form
                .field_view(name, label)
                .required(true)
                .reserve_error_row(true)
                .child(
                    state
                        .form
                        .input(name)
                        .unwrap()
                        .border(false)
                        .placeholder(if name == "code" {
                            "Try taken"
                        } else {
                            "Repeat code"
                        })
                        .on_change(ctx.link().callback(move |event| Msg::Edit(name, event)))
                        .on_blur(ctx.link().callback(move |_| Msg::Blur(name)))
                        .on_submit(ctx.link().callback(|_| Msg::Submit))
                        .automation_id(name),
                )
        };
        let guests = Field::new("Guests").reserve_error_row(true).child(
            NumberInput::bound(&state.guests)
                .input(Input::new("").border(false))
                .min(1.0)
                .max(8.0)
                .required(true)
                .validator(Validator::new().rule(|number: &f64| {
                    if number.fract() == 0.0 {
                        Ok(())
                    } else {
                        Err(ValidationError {
                            message: "Use whole numbers".into(),
                        })
                    }
                }))
                .invalid_message("Use 1 to 8 guests")
                .on_change(ctx.link().callback(Msg::Guests))
                .key("guests"),
        );
        let time = Field::new("Arrival").child(
            TimePicker::new()
                .value(state.time)
                .min(TimeOfDay::new(9, 0).unwrap())
                .max(TimeOfDay::new(18, 0).unwrap())
                .step(15)
                .on_change(ctx.link().callback(Msg::Time)),
        );
        let group = |first: Element, second: Element| -> Element {
            if short {
                VStack::new()
                    .height(Length::Auto)
                    .child(first)
                    .child(second)
                    .into()
            } else {
                HStack::new()
                    .height(Length::Auto)
                    .gap(2)
                    .align(Align::Start)
                    .child(first)
                    .child(second)
                    .into()
            }
        };
        let width = Length::Px(ctx.viewport().w.saturating_sub(3).min(54));
        let details = Form::new()
            .name("Studio reservation")
            .width(width)
            .child(Text::new("Reserve a studio").style(Style::new().bold().fg(Color::Cyan)))
            .child(group(
                field("code", "Booking code").into(),
                field("confirm", "Confirm code").into(),
            ))
            .child(group(guests.into(), time.into()));
        let dates = Form::new().name("Reservation dates").width(width).child(
            DateRangePicker::new()
                .calendar(calendar())
                .stacked(short)
                .gap(2)
                .labels("Od", "Do")
                .start(state.start)
                .end(state.end)
                .on_change(ctx.link().callback(Msg::Dates)),
        );
        let actions = Form::new()
            .name("Confirmation")
            .width(width)
            .child(
                Checkbox::new(false)
                    .variant(CheckboxVariant::Switch)
                    .state(state.reminders)
                    .label("Reminders (mixed uses default)")
                    .on_toggle(ctx.link().callback(Msg::Reminders)),
            )
            .child(
                HStack::new()
                    .gap(1)
                    .height(Length::Auto)
                    .child(Button::new("Reserve").on_click(ctx.link().callback(|_| Msg::Submit)))
                    .child(Button::new("Reset").on_click(ctx.link().callback(|_| Msg::Reset))),
            )
            .child(
                Text::new(if state.saved {
                    "Reservation confirmed"
                } else {
                    "Tab to move · arrows to adjust · Ctrl+Q to quit"
                })
                .overflow(Overflow::Wrap),
            );
        // Reveal a whole section when Tab or failed validation moves focus.
        let mut scroll = ScrollView::new()
            .gap(1)
            .virtualize(false)
            .focusable(false)
            .padding((0, 1))
            .child(Element::from(details).key("details"))
            .child(Element::from(dates).key("dates"))
            .child(Element::from(actions).key("actions"));
        if let Some(key) = ["details", "dates", "actions"]
            .into_iter()
            .find(|key| ctx.has_focus_within_key(*key))
        {
            scroll = scroll.reveal_key(key).reveal_margin(1);
        }
        scroll.into()
    }
}

fn main() -> Result<()> {
    App::new().title("Booking form").mount(Booking).run()
}
