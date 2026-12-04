//! Animated terminal panes demonstrating surface motion and deferred PTY resize.
//!
//! On multi-surface hosts (`max_surfaces > 1`), moving or resizing an `Animated` pane subtree
//! promotes the pane to its own presentation surface, glides its origin and clip at physical-pixel
//! granularity with zero cell damage, and keeps each `Terminal`'s PTY size fixed until the motion
//! settles.
//!
//! Run in a terminal:
//!   cargo run --example animated_panes --features terminal
//!
//! Run natively in tui-lipan-desktop:
//!   cargo run -p tui-lipan-desktop --example gallery -- animated_panes

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use tui_lipan::prelude::*;
use tui_lipan::{TerminalScreenHandle, TerminalViewport};

const MOTION: TransitionConfig = TransitionConfig {
    duration: Duration::from_millis(260),
    easing: Easing::EaseOutQuad,
};

struct AnimatedPanes;

#[derive(Clone, Copy, PartialEq, Eq)]
enum SplitMode {
    Horizontal,
    Vertical,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FloatCorner {
    Hidden,
    TopLeft,
    BottomRight,
}

struct PaneState {
    screen: Rc<RefCell<TerminalScreen>>,
    size: TerminalViewport,
    resizes: usize,
}

impl PaneState {
    fn new(banner: &str, body: &str) -> Self {
        let mut screen = TerminalScreen::new(16, 40, 128);
        screen.process_bytes(format!("\x1b[1;36m{banner}\x1b[0m\r\n{body}\r\n").as_bytes());
        Self {
            screen: Rc::new(RefCell::new(screen)),
            size: TerminalViewport { cols: 40, rows: 16 },
            resizes: 0,
        }
    }

    fn apply_resize(&mut self, vp: TerminalViewport) {
        self.size = vp;
        self.resizes += 1;
        let mut screen = self.screen.borrow_mut();
        screen.resize(vp.rows, vp.cols);
        let msg = format!(
            "\x1b[32m[pty resize #{}]\x1b[0m {}x{}\r\n",
            self.resizes, vp.cols, vp.rows
        );
        screen.process_bytes(msg.as_bytes());
    }
}

struct State {
    left: PaneState,
    right: PaneState,
    float_pane: PaneState,
    swapped: bool,
    wide_second: bool,
    split: SplitMode,
    float_corner: FloatCorner,
}

#[derive(Clone, Copy)]
enum PaneSlot {
    Left,
    Right,
    Float,
}

enum Msg {
    Swap,
    ToggleRatio,
    ToggleSplit,
    CycleFloat,
    PaneResized(PaneSlot, TerminalViewport),
    Quit,
}

impl Component for AnimatedPanes {
    type Message = Msg;
    type Properties = ();
    type State = State;

    fn create_state(&self, (): &()) -> State {
        State {
            left: PaneState::new(
                "Pane A — shell",
                "$ git status --short\r\n\x1b[33m M\x1b[0m src/backend/render/surfaces.rs\r\n$ ",
            ),
            right: PaneState::new(
                "Pane B — build",
                "$ cargo test --lib hosted::\r\n\x1b[32mtest result: ok.\x1b[0m 59 passed; 0 failed\r\n$ ",
            ),
            float_pane: PaneState::new(
                "Floating — logs",
                "\x1b[90m12:00:01\x1b[0m surface promoted (0 cells/frame)\r\n\x1b[90m12:00:02\x1b[0m pty resize deferred until settle\r\n",
            ),
            swapped: false,
            wide_second: false,
            split: SplitMode::Horizontal,
            float_corner: FloatCorner::Hidden,
        }
    }

    fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
        match msg {
            Msg::Swap => ctx.state.swapped = !ctx.state.swapped,
            Msg::ToggleRatio => ctx.state.wide_second = !ctx.state.wide_second,
            Msg::ToggleSplit => {
                ctx.state.split = match ctx.state.split {
                    SplitMode::Horizontal => SplitMode::Vertical,
                    SplitMode::Vertical => SplitMode::Horizontal,
                };
            }
            Msg::CycleFloat => {
                ctx.state.float_corner = match ctx.state.float_corner {
                    FloatCorner::Hidden => FloatCorner::TopLeft,
                    FloatCorner::TopLeft => FloatCorner::BottomRight,
                    FloatCorner::BottomRight => FloatCorner::Hidden,
                };
            }
            Msg::PaneResized(slot, vp) => match slot {
                PaneSlot::Left => ctx.state.left.apply_resize(vp),
                PaneSlot::Right => ctx.state.right.apply_resize(vp),
                PaneSlot::Float => ctx.state.float_pane.apply_resize(vp),
            },
            Msg::Quit => {
                ctx.quit();
                return Update::none();
            }
        }
        Update::render()
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        if handle_shortcut(key, ctx.link()) {
            KeyUpdate::handled(Update::render())
        } else {
            KeyUpdate::unhandled(Update::none())
        }
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let state = &ctx.state;
        let (first_share, second_share) = if state.wide_second {
            (32, 68)
        } else {
            (50, 50)
        };
        let pane_a = build_pane(
            ctx,
            "pane-a",
            format!(
                "Pane A ({}x{}, resizes: {})",
                state.left.size.cols, state.left.size.rows, state.left.resizes
            ),
            PaneSlot::Left,
            &state.left.screen,
            Color::Rgb(16, 22, 32),
            if state.swapped {
                second_share
            } else {
                first_share
            },
            state.split,
        );
        let pane_b = build_pane(
            ctx,
            "pane-b",
            format!(
                "Pane B ({}x{}, resizes: {})",
                state.right.size.cols, state.right.size.rows, state.right.resizes
            ),
            PaneSlot::Right,
            &state.right.screen,
            Color::Rgb(20, 24, 36),
            if state.swapped {
                first_share
            } else {
                second_share
            },
            state.split,
        );

        let (first, second) = if state.swapped {
            (pane_b, pane_a)
        } else {
            (pane_a, pane_b)
        };
        let tiled: Element = match state.split {
            SplitMode::Horizontal => HStack::new().child(first).child(second).into(),
            SplitMode::Vertical => VStack::new().child(first).child(second).into(),
        };

        let workspace: Element = if state.float_corner == FloatCorner::Hidden {
            tiled
        } else {
            let float_rect = match state.float_corner {
                FloatCorner::TopLeft => Rect {
                    x: 4,
                    y: 2,
                    w: 42,
                    h: 10,
                },
                FloatCorner::BottomRight => Rect {
                    x: 44,
                    y: 12,
                    w: 42,
                    h: 10,
                },
                FloatCorner::Hidden => unreachable!(),
            };
            let float_el = build_floating_pane(
                ctx,
                format!(
                    "Floating ({}x{}, resizes: {})",
                    state.float_pane.size.cols,
                    state.float_pane.size.rows,
                    state.float_pane.resizes
                ),
                &state.float_pane.screen,
            );
            ZStack::new()
                .child(tiled)
                .child(
                    Canvas::new()
                        .passthrough(true)
                        .child_at(float_rect, float_el),
                )
                .into()
        };

        let ratio_label = if state.wide_second { "32/68" } else { "50/50" };
        let split_label = match state.split {
            SplitMode::Horizontal => "HStack",
            SplitMode::Vertical => "VStack",
        };
        VStack::new()
            .style(
                Style::new()
                    .bg(Color::Rgb(11, 15, 22))
                    .fg(Color::Rgb(215, 222, 232)),
            )
            .child(
                Text::new(format!(
                    " Animated Panes | {split_label} {ratio_label} | [s] swap  [r] ratio  [l] layout  [f] float  [q] quit"
                ))
                .style(
                    Style::new()
                        .bg(Color::Rgb(24, 32, 46))
                        .fg(Color::Rgb(150, 210, 255)),
                ),
            )
            .child(workspace)
            .into()
    }
}

fn handle_shortcut(key: KeyEvent, link: &Link<Msg>) -> bool {
    match key.code {
        KeyCode::Char('s') | KeyCode::Char(' ') => {
            link.send(Msg::Swap);
            true
        }
        KeyCode::Char('r') => {
            link.send(Msg::ToggleRatio);
            true
        }
        KeyCode::Char('l') => {
            link.send(Msg::ToggleSplit);
            true
        }
        KeyCode::Char('f') => {
            link.send(Msg::CycleFloat);
            true
        }
        KeyCode::Char('q') | KeyCode::Esc => {
            link.send(Msg::Quit);
            true
        }
        _ => false,
    }
}

#[allow(clippy::too_many_arguments)]
fn build_pane(
    ctx: &Context<AnimatedPanes>,
    key: &'static str,
    title: String,
    slot: PaneSlot,
    screen: &Rc<RefCell<TerminalScreen>>,
    bg: Color,
    share_percent: u16,
    split: SplitMode,
) -> Element {
    let key_link = ctx.link().clone();
    let resize_link = ctx.link().clone();
    let mut frame = Frame::new()
        .title(title)
        .border(true)
        .style(Style::new().bg(bg))
        .child(
            Terminal::new()
                .screen(TerminalScreenHandle::new(Rc::clone(screen)))
                .on_key(KeyHandler::new(move |ev: KeyEvent| {
                    handle_shortcut(ev, &key_link)
                }))
                .on_resize(Callback::new(move |vp: TerminalViewport| {
                    resize_link.send(Msg::PaneResized(slot, vp));
                })),
        );
    match split {
        SplitMode::Horizontal => {
            frame = frame.width(Length::Percent(share_percent));
        }
        SplitMode::Vertical => {
            frame = frame.height(Length::Percent(share_percent));
        }
    }
    Animated::new(frame)
        .position_transition(true)
        .size_transition(true)
        .transition(MOTION)
        .key(key)
}

fn build_floating_pane(
    ctx: &Context<AnimatedPanes>,
    title: String,
    screen: &Rc<RefCell<TerminalScreen>>,
) -> Element {
    let key_link = ctx.link().clone();
    let resize_link = ctx.link().clone();
    Animated::new(
        Frame::new()
            .title(title)
            .border(true)
            .style(Style::new().bg(Color::Rgb(26, 22, 38)))
            .child(
                Terminal::new()
                    .screen(TerminalScreenHandle::new(Rc::clone(screen)))
                    .on_key(KeyHandler::new(move |ev: KeyEvent| {
                        handle_shortcut(ev, &key_link)
                    }))
                    .on_resize(Callback::new(move |vp: TerminalViewport| {
                        resize_link.send(Msg::PaneResized(PaneSlot::Float, vp));
                    })),
            ),
    )
    .position_transition(true)
    .size_transition(true)
    .transition(MOTION)
    .key("pane-float")
}

fn main() -> tui_lipan::Result<()> {
    App::new()
        .focus_policy(FocusPolicy::Auto)
        .mount(AnimatedPanes)
        .run()
}
