use tui_lipan::prelude::*;
use tui_lipan::{CheckboxVariant, SlotRegistry};

const WIDGETS: [&str; 6] = [
    "ProgressBar",
    "Sparkline",
    "Slider",
    "Checkbox",
    "Button",
    "Text",
];

pub struct Playground {
    slots: SlotRegistry<usize>,
}

impl Playground {
    fn new() -> Self {
        let mut slots = SlotRegistry::new();
        slots.register("toolbar", "index", 0, |index: &usize| {
            Some(Text::new(format!("{:02} / {:02}", index + 1, WIDGETS.len())).into())
        });
        Self { slots }
    }
}

pub struct State {
    page: crate::guide::Page,
    index: usize,
    amount: u8,
    alternate: bool,
}

pub enum Message {
    Read(&'static str),
    Select(usize),
    Set(f64),
    Variant(bool),
}

impl Component for Playground {
    type Properties = ();
    type State = State;
    type Message = Message;

    fn create_state(&self, _: &()) -> State {
        State {
            page: crate::guide::Page::Demo,
            index: 0,
            amount: 65,
            alternate: false,
        }
    }

    fn update(&mut self, msg: Message, ctx: &mut Context<Self>) -> Update {
        match msg {
            Message::Read(body) => {
                ctx.state.page = crate::guide::Page::Article(body);
                ctx.request_focus("guide");
            }
            Message::Select(index) => ctx.state.index = index,
            Message::Set(value) => ctx.state.amount = value.round().clamp(0.0, 100.0) as u8,
            Message::Variant(value) => ctx.state.alternate = value,
        }
        Update::render()
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        use crate::guide::Page;
        match (&ctx.state.page, key.code) {
            (Page::Demo, KeyCode::Char('/')) | (Page::Article(_), KeyCode::Esc) => {
                ctx.state.page = Page::Search;
                ctx.request_focus("topic");
                return KeyUpdate::handled(Update::render());
            }
            (Page::Search, KeyCode::Esc) => {
                ctx.state.page = Page::Demo;
                return KeyUpdate::handled(Update::render());
            }
            (Page::Demo, _) => {}
            _ => return KeyUpdate::unhandled(Update::none()),
        }
        match key.code {
            KeyCode::Char('q') | KeyCode::Esc => ctx.quit(),
            KeyCode::Char(c @ '1'..='6') => {
                ctx.state.index = c as usize - '1' as usize;
            }
            KeyCode::Char('v') => ctx.state.alternate = !ctx.state.alternate,
            KeyCode::Char('+') => ctx.state.amount = (ctx.state.amount + 5).min(100),
            KeyCode::Char('-') => ctx.state.amount = ctx.state.amount.saturating_sub(5),
            _ => return KeyUpdate::unhandled(Update::none()),
        }
        KeyUpdate::handled(Update::render())
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        match ctx.state.page {
            crate::guide::Page::Search => return crate::guide::search(ctx),
            crate::guide::Page::Article(body) => return crate::guide::article(body),
            crate::guide::Page::Demo => {}
        }
        let State {
            index,
            amount,
            alternate,
            ..
        } = ctx.state;
        let width = ctx.viewport().w;
        let compact = width < 68 || ctx.viewport().h < 16;
        let accent = Style::new().fg(Color::Rgb(92, 220, 192));
        let code = Style::new().fg(Color::Rgb(255, 195, 120));
        let link = ctx.link();
        let change = link.callback(Message::Set);
        let variant = link.callback(|e: CheckboxEvent| Message::Variant(e.state.is_checked()));
        let (preview, source): (Element, String) = match index {
            0 => (
                ProgressBar::new(f64::from(amount) / 100.0)
                    .progress_style(ProgressStyle::Rect)
                    .inverted(alternate)
                    .filled_style(accent)
                    .into(),
                format!(
                    "ProgressBar::new({:.2})\n    .progress_style(ProgressStyle::Rect)\n    .inverted({alternate})",
                    f64::from(amount) / 100.0
                ),
            ),
            1 => {
                let samples = [
                    14,
                    56,
                    22,
                    38,
                    67,
                    45,
                    80,
                    57,
                    48,
                    71,
                    16,
                    u64::from(amount),
                ];
                (
                    Sparkline::new(samples)
                        .max(100)
                        .mirror_x(alternate)
                        .style(accent)
                        .into(),
                    format!("Sparkline::new(samples)\n    .max(100)\n    .mirror_x({alternate})"),
                )
            }
            2 => (
                Slider::new(f64::from(amount))
                    .show_value(!alternate)
                    .filled_track_style(accent)
                    .on_change(change.clone())
                    .into(),
                format!("Slider::new({amount}.0)\n    .show_value({})", !alternate),
            ),
            3 => (
                Checkbox::new(alternate)
                    .variant(CheckboxVariant::Switch)
                    .label("Notifications")
                    .on_toggle(variant.clone())
                    .into(),
                format!(
                    "Checkbox::new({alternate})\n    .variant(CheckboxVariant::Switch)\n    .label(\"Notifications\")"
                ),
            ),
            4 => {
                let label = if alternate { "Resume" } else { "Pause" };
                (
                    Button::new(label)
                        .on_click(link.callback(move |_| Message::Variant(!alternate)))
                        .into(),
                    format!("Button::new(\"{label}\")"),
                )
            }
            _ => {
                let style = if alternate {
                    Style::new().bold()
                } else {
                    Style::new().dim()
                };
                let method = if alternate { "bold" } else { "dim" };
                (
                    Text::new(format!("Build {amount}")).style(style).into(),
                    format!("Text::new(\"Build {amount}\")\n    .style(Style::new().{method}())"),
                )
            }
        };
        let mut toolbar = HStack::new()
            .height(Length::Px(1))
            .child(Text::new("LIPAN   /   Playground").style(accent.bold()))
            .child(Spacer::new());
        for child in self.slots.render("toolbar", &index) {
            toolbar = toolbar.child(child);
        }
        let mut panel = VStack::new()
            .gap(u16::from(!compact))
            .padding((0, 1))
            .child(Text::new(WIDGETS[index]).style(accent.bold()))
            .child(preview);
        if matches!(index, 0 | 1 | 5) {
            panel = panel.child(
                Slider::new(f64::from(amount))
                    .filled_track_style(accent)
                    .on_change(change),
            );
        }
        if !matches!(index, 3 | 4) {
            panel = panel.child(
                Checkbox::new(alternate)
                    .label(["Invert", "Mirror", "Hide value", "", "", "Bold"][index])
                    .on_toggle(variant),
            );
        }
        panel = panel.child(Text::new("Builder").style(Style::new().dim()));
        let mut snippet = VStack::new().gap(0).height(Length::Auto);
        for line in source.lines() {
            snippet = snippet.child(Text::new(line.to_owned()).style(code));
        }
        panel = panel.child(snippet);
        let mut body = HStack::new().gap(1);
        if !compact {
            let menu = List::new()
                .items(WIDGETS.map(ListItem::new))
                .selected(index)
                .on_select(link.callback(|e: ListEvent| Message::Select(e.index)))
                .render_rows(move |row| {
                    let prefix = if row.selected { "›" } else { " " };
                    Text::new(format!(
                        "{prefix} {}  {}",
                        row.index + 1,
                        row.label()[0].content
                    ))
                    .style(if row.selected {
                        accent.bold()
                    } else {
                        row.style
                    })
                    .into()
                });
            body = body.child(
                Frame::new()
                    .width(Length::Px(22))
                    .title("Widgets")
                    .border(true)
                    .padding((1, 0))
                    .child(menu),
            );
        }
        body = body.child(
            Frame::new()
                .title("Preview")
                .border(true)
                .padding((u16::from(!compact), 0))
                .child(panel),
        );
        let hint = if compact {
            "1-6 · v · +/- · / docs · q quit"
        } else {
            "1–6 choose   Tab focus   v toggle   +/- adjust   / docs   q quit"
        };
        VStack::new()
            .padding(u16::from(!compact))
            .gap(u16::from(!compact))
            .child(toolbar)
            .child(body)
            .child(Text::new(hint).style(Style::new().dim()))
            .into()
    }
}

pub fn run() -> tui_lipan::Result<()> {
    App::new().mount(Playground::new()).run()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tui_lipan::{Rect, TestBackend};

    #[test]
    fn search_opens_the_matching_guide_and_can_return() {
        let mut app = TestBackend::new(Playground::new());
        app.render();
        for code in [
            KeyCode::Char('/'),
            KeyCode::Char('H'),
            KeyCode::Char('e'),
            KeyCode::Char('x'),
            KeyCode::Enter,
        ] {
            app.send_key(KeyEvent::new(code, KeyMods::NONE)).unwrap();
            app.render();
        }
        let frame = app.capture_frame().plain_text();
        assert!(frame.contains("HexArea"), "{frame}");
        for _ in 0..2 {
            app.send_key(KeyEvent::new(KeyCode::Esc, KeyMods::NONE))
                .unwrap();
            app.render();
        }
        assert!(app.capture_frame().plain_text().contains("Playground"));
    }

    #[test]
    fn preview_and_code_follow_controls_at_two_sizes() {
        for width in [48, 90] {
            let mut app = TestBackend::new_with_viewport(
                Playground::new(),
                Rect {
                    x: 0,
                    y: 0,
                    w: width,
                    h: 23,
                },
            );
            app.render();
            for c in ['+', 'v'] {
                app.send_key(KeyEvent::new(KeyCode::Char(c), KeyMods::NONE))
                    .unwrap();
                app.render();
            }
            let frame = app.capture_frame().plain_text();
            assert!(
                frame.contains("ProgressBar::new(0.70)") && frame.contains(".inverted(true)"),
                "{frame}"
            );
            if width == 90 {
                app.focus_next();
                app.send_key(KeyEvent::new(KeyCode::Down, KeyMods::NONE))
                    .unwrap();
                app.render();
                let frame = app.capture_frame().plain_text();
                assert!(frame.contains("Sparkline::new(samples)"), "{frame}");
            }
        }
    }
}
