//! Run with `cargo run --example canvas_anchors`. Resize, press Space to
//! expand filters, or scroll the readings. Press q to quit.
use tui_lipan::prelude::*;

struct Readings;

// Canvas coordinates are local. Clamp the size before subtracting it from
// the far edges so even a one-cell viewport keeps the panel on screen.
fn bottom_right(area: Rect, width: u16, height: u16) -> Rect {
    let w = width.min(area.w);
    let h = height.min(area.h);
    Rect {
        x: i16::try_from(area.w - w).unwrap_or(i16::MAX),
        y: i16::try_from(area.h - h).unwrap_or(i16::MAX),
        w,
        h,
    }
}

impl Component for Readings {
    type State = bool;
    type Properties = ();
    type Message = ();
    fn create_state(&self, _: &()) -> bool {
        false
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        // This Canvas fills the root. For a nested pane pass its own size.
        let area = ctx.viewport();
        let footer = bottom_right(area, 32, 1);
        let rows = if ctx.state { 3 } else { 1 };
        let filters = Flow::new().gap(1).row_gap(0).max_rows(rows).children(
            [
                "Wind", "Rain", "Cloud", "Fog", "Snow", "Hail", "Frost", "Sun", "Heat", "UV",
            ]
            .map(|name| {
                Text::new(name)
                    .overflow(Overflow::Ellipsis)
                    .style(Style::new().fg(Color::Cyan))
                    .into()
            }),
        );
        let mut stations = Grid::new().auto_fit(16).gap_x(2).height(Length::Auto);
        for (name, value) in [
            ("Harbor", 12),
            ("Quay", 14),
            ("Hills", 9),
            ("Park", 15),
            ("Bridge", 13),
            ("Marsh", 10),
            ("Valley", 11),
            ("Summit", 5),
        ] {
            stations = stations
                .child(Text::new(format!("{name:<8} {value:>2} °C")).overflow(Overflow::Ellipsis));
        }
        let body = HStack::new()
            .child(
                ScrollView::new()
                    .scrollbar(false)
                    .child(stations)
                    .key("stations"),
            )
            .child(Scrollbar::new("stations"));
        let board = VStack::new()
            .child(
                Text::new("Weather stations")
                    .style(Style::new().bold())
                    .overflow(Overflow::Ellipsis),
            )
            .child(filters)
            .child(body);
        let hint = if ctx.state {
            "Space  Fewer filters    q  Quit"
        } else {
            "Space  More filters     q  Quit"
        };
        Canvas::new()
            .child_at(
                Rect {
                    x: 0,
                    y: 0,
                    w: area.w,
                    h: area.h.saturating_sub(footer.h),
                },
                board,
            )
            .child_at(
                footer,
                Text::new(hint)
                    .overflow(Overflow::Ellipsis)
                    .style(Style::new().fg(Color::Yellow))
                    .key("hint"),
            )
            .into()
    }

    fn update(&mut self, _: (), ctx: &mut Context<Self>) -> Update {
        ctx.state = !ctx.state;
        Update::render()
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        match key.code {
            KeyCode::Char(' ') => KeyUpdate::handled(self.update((), ctx)),
            KeyCode::Char('q') => {
                ctx.quit();
                KeyUpdate::handled(Update::none())
            }
            _ => KeyUpdate::unhandled(Update::none()),
        }
    }
}

fn main() -> Result<()> {
    App::new().title("Canvas anchors").mount(Readings).run()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tui_lipan::TestBackend;

    #[test]
    fn footer_tracks_the_corner_as_grid_and_scrollbar_reflow() {
        let mut ui = TestBackend::new(Readings);
        for (w, h) in [(80, 10), (19, 6), (1, 1), (80, 10)] {
            ui.set_viewport(Rect { x: 0, y: 0, w, h });
            ui.render();
            let hint = ui.rect_of_key(&"hint".into()).unwrap();
            assert_eq!(hint.y, h as i16 - 1);
            assert_eq!(hint.x, w.saturating_sub(32) as i16);
            let frame = ui.capture_frame();
            let text = frame.plain_text();
            if w == 80 {
                assert!(text.contains("Summit") && text.contains("Quit"), "{text}");
                assert!(!text.contains('█'));
            } else if w == 19 {
                assert!(
                    text.contains("Harbor") && !text.contains("Summit"),
                    "{text}"
                );
                assert_ne!(frame.row(2)[18].symbol, " ");
                ui.send_key(KeyEvent::new(KeyCode::Char(' '), Default::default()))
                    .unwrap();
                assert!(ui.capture_frame().plain_text().contains("Fewer"));
            }
        }
    }
}
