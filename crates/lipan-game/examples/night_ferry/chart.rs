use lipan_game::{Camera, Playback, Point, Scene, Sprite, SpriteClip, TileMap};
use tui_lipan::AsciiCell;
use tui_lipan::automation::{SemanticLive, SemanticRole};
use tui_lipan::prelude::*;

use super::{FOG_TICK, LIGHTS, PORT, Phase, STEP, Voyage, too_small};

const INK: Color = Color::rgb(7, 17, 35);
const PANEL: Color = Color::rgb(19, 40, 65);
const FOAM: Color = Color::rgb(219, 246, 245);
const MINT: Color = Color::rgb(85, 235, 206);
const GOLD: Color = Color::rgb(255, 213, 106);
const CORAL: Color = Color::rgb(255, 127, 108);
const WIDTH: u16 = 104;
const HEIGHT: u16 = 32;

pub(super) enum Tile {
    Sea,
    Shoal,
    Sand,
    Grove,
}

impl Tile {
    fn at(p: Point) -> Self {
        // Overlap ellipses to carve coves. The shore and the collision
        // grid always come from the same sample.
        let islands = [
            (5, 4, 13, 5),
            (9, 26, 12, 5),
            (17, 28, 8, 3),
            (25, 8, 7, 3),
            (32, 23, 10, 4),
            (43, 13, 6, 3),
            (54, 27, 10, 5),
            (59, 2, 12, 3),
            (67, 16, 10, 4),
            (70, 17, 6, 3),
            (83, 8, 7, 3),
            (94, 25, 11, 5),
        ];
        let distance = islands
            .iter()
            .map(|&(x, y, w, h)| {
                let dx = p.x - x;
                let dy = p.y - y;
                100 * dx * dx / (w * w) + 100 * dy * dy / (h * h)
            })
            .min()
            .unwrap();
        match distance + (p.x * 17 + p.y * 11) % 14 {
            ..=54 => Self::Grove,
            55..=90 => Self::Sand,
            91..=139 => Self::Shoal,
            _ => Self::Sea,
        }
    }

    pub(super) fn is_land(&self) -> bool {
        matches!(self, Self::Sand | Self::Grove)
    }

    fn paint(&self, p: Point, ticks: u32) -> AsciiCell {
        let seed = ((p.x + p.y * i32::from(WIDTH)) as u32)
            .wrapping_mul(0x9e37_79b9)
            .rotate_left(11);
        let wave = (seed + ticks / 2) % 47;
        let (ch, fg, bg) = match self {
            Self::Sea => {
                let ch = match wave {
                    0..=1 => '~',
                    16 | 29 => '.',
                    _ => ' ',
                };
                (ch, Color::rgb(66, 140, 171), Color::rgb(10, 42, 73))
            }
            Self::Shoal => (
                if wave < 11 { '~' } else { ' ' },
                MINT,
                Color::rgb(17, 93, 117),
            ),
            Self::Sand => (
                if seed.is_multiple_of(3) { '.' } else { ':' },
                Color::rgb(175, 140, 93),
                Color::rgb(242, 201, 140),
            ),
            Self::Grove => (
                match seed % 5 {
                    0 => '^',
                    1 => '.',
                    _ => '▲',
                },
                if seed.is_multiple_of(4) {
                    Color::rgb(187, 225, 125)
                } else {
                    Color::rgb(21, 86, 73)
                },
                Color::rgb(77, 159, 111),
            ),
        };
        AsciiCell::new(ch).style(Style::new().fg(fg).bg(bg))
    }
}

fn art(rows: &[&str]) -> Sprite {
    Sprite::from_rows(rows, |ch| {
        let color = match ch {
            ' ' => return None,
            '*' | '-' | '+' | '.' | 'O' => GOLD,
            '>' | '=' | '#' => CORAL,
            _ => FOAM,
        };
        Some(AsciiCell::new(ch).style(Style::new().fg(color).bold()))
    })
    .expect("rectangular sprite")
}

pub(super) struct Chart {
    pub(super) map: TileMap<Tile>,
    boat: Sprite,
    tower: Sprite,
    lit_tower: Sprite,
    light: SpriteClip,
}

impl Chart {
    pub(super) fn new() -> Self {
        Self {
            map: TileMap::from_fn(WIDTH, HEIGHT, Tile::at),
            boat: art(&["  |> ", r" /|\ ", r"\===/"]),
            tower: art(&["  ^  ", " [O] ", " |#| ", "/___\\"]),
            lit_tower: art(&["    ^    ", "*--[*]--*", "   |#|   ", "  /___\\  "]),
            light: SpriteClip::new(
                [
                    (art(&["  +  ", "- * -", "  +  "]), STEP * 2),
                    (art(&["  .  ", " +*+ ", "  .  "]), STEP),
                    (art(&["     ", "  *  ", "     "]), STEP * 3),
                ],
                Playback::Loop,
            )
            .expect("nonempty light clip"),
        }
    }

    fn water(&self, game: &Voyage, w: u16, h: u16) -> Element {
        let target = if game.phase == Phase::Docked {
            PORT
        } else {
            game.boat
        };
        let camera = Camera::new(w, h).follow(target, self.map.bounds());
        let mut scene = Scene::new(camera);
        scene.tiles(&self.map, |p, tile| Some(tile.paint(p, game.ticks)));
        // Once docked, show the three lights installed in the tower.
        if game.phase == Phase::Docked {
            scene.sprite(&self.lit_tower, Point::new(PORT.x - 4, PORT.y - 2));
        } else {
            let elapsed = STEP * game.ticks;
            scene.sprite(&self.tower, Point::new(PORT.x - 2, PORT.y - 2));
            for &p in &game.lights {
                let phase = STEP * p.y.unsigned_abs();
                scene.clip(
                    &self.light,
                    elapsed.saturating_add(phase),
                    Point::new(p.x - 2, p.y - 1),
                );
            }
            scene.sprite(&self.boat, Point::new(game.boat.x - 2, game.boat.y - 1));
        }
        let description = if game.phase == Phase::Docked {
            "The boat has docked. All three lights shine from the tower.".to_string()
        } else {
            format!(
                "Boat at column {}, row {}. {} lights left. Port at {}, {}.",
                game.boat.x,
                game.boat.y,
                game.lights.len(),
                PORT.x,
                PORT.y
            )
        };
        Element::from(scene.into_canvas())
            .automation_id("chart")
            .semantic_role(SemanticRole::Image)
            .semantic_name(description)
    }

    pub(super) fn view(&self, game: &Voyage, viewport: Rect) -> Element {
        let center = Center::new().style(Style::new().bg(INK));
        if too_small(viewport) {
            return center
                .child(Text::new("Resize to 32x10 / Q quit").style(Style::new().fg(FOAM)))
                .into();
        }
        let w = viewport.w.min(WIDTH);
        let compact = w < 62;
        let rows = if compact { 4 } else { 3 };
        let h = (viewport.h - rows).min(HEIGHT);
        let progress = LIGHTS.len() - game.lights.len();
        let mut layout = VStack::new()
            .gap(0)
            .style(Style::new().bg(INK))
            .child(header(game, w, compact, progress))
            .child(self.water(game, w, h))
            .child(notice(game, w, compact, progress));
        let pause_key = if game.phase == Phase::Paused {
            "resume"
        } else {
            "pause"
        };
        let toggle = if game.calm { "timed" } else { "calm" };
        let keys = if compact {
            layout = layout.child(keys(&[("Arrows", "sail"), ("P", pause_key)]));
            keys(&[("M", toggle), ("R", "reset"), ("Q", "quit")])
        } else {
            keys(&[
                ("Arrows/WASD", "sail"),
                ("P", pause_key),
                ("M", toggle),
                ("R", "reset"),
                ("Q", "quit"),
            ])
        };
        center
            .width(Size::Fixed(w))
            .height(Size::Fixed(h + rows))
            .child(layout.child(keys))
            .into()
    }
}

fn keys(items: &[(&str, &str)]) -> Text {
    Text::from_spans(items.iter().flat_map(|(key, action)| {
        [
            Span::new(format!(" {key} ")).fg(MINT).bold(),
            Span::new(format!("{action}  ")).fg(FOAM),
        ]
    }))
}

fn header(game: &Voyage, w: u16, compact: bool, progress: usize) -> Text {
    let seconds = (STEP * FOG_TICK.saturating_sub(game.ticks))
        .as_millis()
        .div_ceil(1000);
    let time = if game.calm {
        "CALM".to_string()
    } else {
        format!("{seconds}s")
    };
    let score = if compact {
        format!("* {progress}/3")
    } else {
        format!("LIGHTS  {progress} / 3")
    };
    let title = " NIGHT FERRY ";
    let fog = if game.calm || compact || game.phase == Phase::Fog {
        ""
    } else if game.phase == Phase::Docked {
        "REMAINING "
    } else {
        "FOG IN "
    };
    let stats = format!("{score}    {fog}{time} ");
    let gap = " ".repeat(usize::from(w).saturating_sub(title.len() + stats.len()));
    Text::from_spans([
        Span::new(title).fg(INK).bg(MINT).bold(),
        Span::new(gap),
        Span::new(stats)
            .fg(if seconds <= 15 && !game.calm {
                CORAL
            } else {
                GOLD
            })
            .bold(),
    ])
    .style(Style::new().bg(INK))
}

fn notice(game: &Voyage, w: u16, compact: bool, progress: usize) -> Element {
    let target = if game.lights.is_empty() {
        "Port"
    } else {
        "Light"
    };
    let bearing = game.bearing();
    let guide = if matches!(game.phase, Phase::Ready | Phase::Sailing) {
        if compact {
            bearing.clone()
        } else {
            format!("{target}  /  {bearing}")
        }
    } else {
        String::new()
    };
    let status = if !game.calm && !compact && game.phase == Phase::Ready {
        "Gather the lights (*) and dock before fog"
    } else {
        game.status()
    };
    let gap = " ".repeat(usize::from(w).saturating_sub(2 + status.len() + guide.len()));
    let notice = Text::from_spans([
        Span::new(format!(" {status}"))
            .fg(if game.grounded || game.phase == Phase::Fog {
                CORAL
            } else {
                FOAM
            })
            .bold(),
        Span::new(gap),
        Span::new(format!("{guide} ")).fg(MINT),
    ])
    .style(Style::new().bg(PANEL));
    Element::from(notice)
        .semantic_role(SemanticRole::Status)
        .semantic_live(SemanticLive::Polite)
        .semantic_name(format!(
            "{status}. {progress} of 3 lights. {target} {bearing}"
        ))
}
