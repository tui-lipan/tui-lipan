//! Explore a palette with the arrow keys or a mouse.
//! Run with `cargo run --example custom_widget`.

use tui_lipan::prelude::*;
use tui_lipan::{CustomCanvas, SemanticRole};

const HUES: [(&str, [u8; 3]); 8] = [
    ("Rose", [242, 84, 125]),
    ("Coral", [252, 127, 92]),
    ("Gold", [248, 191, 74]),
    ("Pear", [161, 206, 84]),
    ("Jade", [46, 203, 160]),
    ("Lagoon", [38, 182, 221]),
    ("Iris", [102, 127, 244]),
    ("Orchid", [174, 100, 235]),
];
const INK: Color = Color::Rgb(16, 21, 37);
const PAPER: Color = Color::Rgb(231, 238, 255);

#[derive(Clone, Copy, PartialEq, Eq)]
struct Swatch {
    column: u16,
    row: u16,
}

impl Swatch {
    const START: Self = Self { column: 4, row: 1 };

    fn rgb(self) -> [u8; 3] {
        HUES[usize::from(self.column)].1.map(|c| match self.row {
            0 => c + (255 - c) / 2,
            1 => c,
            2 => c - c / 3,
            _ => c / 3,
        })
    }

    fn from_click(event: MouseRegionEvent) -> Self {
        Self {
            column: event.local_x * 8 / event.target_w,
            row: event.local_y * 4 / event.target_h,
        }
    }

    fn navigate(mut self, key: KeyEvent) -> Option<Self> {
        if key.mods != KeyMods::NONE {
            return None;
        }
        match key.code {
            KeyCode::Left => self.column = self.column.saturating_sub(1),
            KeyCode::Right => self.column = (self.column + 1).min(7),
            KeyCode::Up => self.row = self.row.saturating_sub(1),
            KeyCode::Down => self.row = (self.row + 1).min(3),
            KeyCode::Home => self = Self::START,
            _ => return None,
        }
        Some(self)
    }

    fn draw(self, canvas: &mut CustomCanvas<'_>) {
        let w = canvas.width();
        let h = canvas.height();
        let blank = " ".repeat(usize::from(w.div_ceil(8)));
        let marker = if canvas.focused() && canvas.theme().focus_decoration {
            "◆"
        } else {
            "◇"
        };
        for y in canvas.visible_rows() {
            let row = y * 4 / h;
            for column in 0..8 {
                let start = (column * w).div_ceil(8);
                let end = ((column + 1) * w).div_ceil(8);
                if start == end {
                    continue;
                }
                let here = Self { column, row };
                let [r, g, b] = here.rgb();
                let style = Style::new().bg(Color::Rgb(r, g, b));
                canvas.text(start, y, &blank[..usize::from(end - start)], style);
                let center_x = start + (end - start) / 2;
                let center_y = (row * h).div_ceil(4) + h / 8;
                if here == self && y == center_y {
                    let fg = if row < 2 { INK } else { PAPER };
                    canvas.text(center_x, y, marker, style.fg(fg).bold());
                }
            }
        }
    }
}

struct Palette;

impl Component for Palette {
    type State = Swatch;
    type Message = Swatch;
    type Properties = ();

    fn create_state(&self, _: &()) -> Swatch {
        Swatch::START
    }

    fn update(&mut self, next: Swatch, ctx: &mut Context<Self>) -> Update {
        if next == ctx.state {
            return Update::none();
        }
        ctx.state = next;
        Update::render()
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        if key.is(KeyCode::Char('q')) || key.is(KeyCode::Esc) {
            ctx.quit();
            return KeyUpdate::handled(Update::none());
        }
        KeyUpdate::unhandled(Update::none())
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let selected = ctx.state;
        let [r, g, b] = selected.rgb();
        let name = HUES[usize::from(selected.column)].0;
        let value = format!("{name} {}   #{r:02X}{g:02X}{b:02X}", selected.row + 1);
        let grid = CustomWidget::new(move |canvas| selected.draw(canvas))
            .measure(|w, _| (48, if w.is_some_and(|w| w < 32) { 4 } else { 8 }))
            .revision(u64::from(selected.row * 8 + selected.column))
            .on_key(ctx.link().key_handler(move |key| selected.navigate(key)))
            .on_click(ctx.link().callback(Swatch::from_click))
            .semantic_role(SemanticRole::Group)
            .semantic_name("Color palette")
            .semantic_description("Use arrow keys to select a hue and shade. Home resets.")
            .semantic_value(value.clone())
            .key("palette")
            .automation_id("colors");

        let narrow = ctx.viewport().w < 44;
        let guide = if narrow {
            "Arrows / click   q quit"
        } else {
            "Arrows or click     Home reset     q quit"
        };
        ui! {
            Center::new().style(Style::new().bg(INK)) => {
                Frame::new()
                    .title(" Swatches ")
                    .border_style(BorderStyle::Rounded)
                    .style(Style::new().fg(Color::Rgb(118, 137, 171)))
                    .padding((0, 1)) => {
                    VStack::new().gap(1).height(Length::Auto) => {
                        Text::new(value).style(Style::new().fg(PAPER).bold()),
                        grid,
                        Text::new(guide).style(Style::new().fg(Color::Rgb(176, 191, 221))),
                    },
                },
            }
        }
    }
}

fn main() -> Result<()> {
    App::new()
        .focus_policy(FocusPolicy::Auto)
        .mount(Palette)
        .run()
}
