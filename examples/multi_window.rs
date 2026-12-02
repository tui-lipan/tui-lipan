//! Multiple native OS windows sharing state on a multi-window host.
//!
//! Demonstrates `HostServices::open_window`, `focus_window`, and `close_window` with Model 1
//! (one `HostedApp` per OS window) and command-based detach / re-attach:
//!
//! - Detach any workspace into its own OS window (`d`).
//! - Edit shared state from either window (`+` / `Space`); the sibling window wakes via `Link`
//!   and updates immediately while untouched windows remain idle.
//! - Focus a detached window (`f`) or re-attach it back into the main window (`r`).
//! - Closing a detached window leaves the main window alive; closing the last window exits.
//!
//! Run natively in tui-lipan-desktop:
//!   cargo run -p tui-lipan-desktop --example gallery -- multi_window
//!
//! Run in a terminal (shows graceful unsupported feedback):
//!   cargo run --example multi_window

use std::cell::RefCell;
use std::rc::Rc;

use tui_lipan::host::{HostWindowId, ServiceResult, WindowRequest};
use tui_lipan::prelude::*;

struct Workspace {
    title: &'static str,
    accent: Color,
    counter: u32,
    detached: Option<HostWindowId>,
    detached_link: Option<Link<DetachedMsg>>,
    notes: Vec<String>,
}

struct SharedState {
    workspaces: Vec<Workspace>,
    main_link: Option<Link<MainMsg>>,
}

impl SharedState {
    fn new() -> Self {
        Self {
            workspaces: vec![
                Workspace {
                    title: "Workspace 1 · Editor",
                    accent: Color::Rgb(137, 180, 250),
                    counter: 3,
                    detached: None,
                    detached_link: None,
                    notes: vec![
                        String::from("src/host/services.rs — HostServices window requests"),
                        String::from("crates/render/src/renderer.rs — shared GpuContext"),
                    ],
                },
                Workspace {
                    title: "Workspace 2 · Build",
                    accent: Color::Rgb(166, 227, 161),
                    counter: 1,
                    detached: None,
                    detached_link: None,
                    notes: vec![String::from("cargo test --workspace — all green")],
                },
                Workspace {
                    title: "Workspace 3 · Logs",
                    accent: Color::Rgb(249, 226, 175),
                    counter: 2,
                    detached: None,
                    detached_link: None,
                    notes: vec![String::from(
                        "idle windows: 0 wakeups, 1 shared glyph atlas",
                    )],
                },
            ],
            main_link: None,
        }
    }

    fn increment(&mut self, index: usize, source: &str) {
        if let Some(ws) = self.workspaces.get_mut(index) {
            ws.counter += 1;
            ws.notes
                .push(format!("#{} updated from {source}", ws.counter));
            if ws.notes.len() > 6 {
                ws.notes.remove(0);
            }
            if let Some(link) = &ws.detached_link {
                link.send(DetachedMsg::Sync);
            }
        }
        if let Some(link) = &self.main_link {
            link.send(MainMsg::Sync);
        }
    }

    fn mark_reattached(&mut self, index: usize, reason: &str) {
        if let Some(ws) = self.workspaces.get_mut(index) {
            if ws.detached.is_none() && ws.detached_link.is_none() {
                return;
            }
            ws.detached = None;
            ws.detached_link = None;
            ws.notes.push(format!("re-attached ({reason})"));
            if ws.notes.len() > 6 {
                ws.notes.remove(0);
            }
        }
        if let Some(link) = &self.main_link {
            link.send(MainMsg::Sync);
        }
    }
}

struct MainApp {
    shared: Rc<RefCell<SharedState>>,
    auto_detach: bool,
}

struct MainState {
    selected: usize,
    status: String,
}

#[derive(Clone, Debug)]
enum MainMsg {
    Opened(usize, ServiceResult<HostWindowId>),
    Sync,
}

impl MainApp {
    fn detach_selected(&self, index: usize, ctx: &mut Context<Self>) -> Update {
        if !ctx.host().supports_windows() {
            ctx.state.status = String::from("Host does not support multiple OS windows (terminal)");
            return Update::render();
        }
        let existing = self.shared.borrow().workspaces[index].detached;
        if let Some(id) = existing {
            match ctx.host().focus_window(id) {
                Ok(()) => {
                    ctx.state.status = format!("Focused detached window #{}", id.0);
                }
                Err(err) => {
                    ctx.state.status = format!("Focus failed: {err}");
                }
            }
            return Update::render();
        }

        let title = format!(
            "{} — Detached",
            self.shared.borrow().workspaces[index].title
        );
        let shared = Rc::clone(&self.shared);
        let request = WindowRequest::component(
            App::new().focus_policy(FocusPolicy::Auto),
            DetachedApp { shared, index },
            (),
        )
        .title(title)
        .cells(58, 18);

        match ctx.host().open_window(
            request,
            ctx.link()
                .callback(move |result| MainMsg::Opened(index, result)),
        ) {
            Ok(()) => {
                ctx.state.status = String::from("Opening detached window...");
            }
            Err(err) => {
                ctx.state.status = format!("Open window refused: {err}");
            }
        }
        Update::render()
    }
}

impl Component for MainApp {
    type Message = MainMsg;
    type Properties = ();
    type State = MainState;

    fn create_state(&self, (): &()) -> MainState {
        MainState {
            selected: 0,
            status: String::from(
                "d detach · f focus · r re-attach · + increment shared state · q quit",
            ),
        }
    }

    fn init(&mut self, ctx: &mut Context<Self>) -> Update {
        self.shared.borrow_mut().main_link = Some(ctx.link().clone());
        let _ = ctx.host().set_title("Workspaces — Main");
        if self.auto_detach && ctx.host().supports_windows() {
            return self.detach_selected(0, ctx);
        }
        Update::none()
    }

    fn update(&mut self, msg: MainMsg, ctx: &mut Context<Self>) -> Update {
        match msg {
            MainMsg::Opened(index, Ok(id)) => {
                {
                    let mut shared = self.shared.borrow_mut();
                    if let Some(ws) = shared.workspaces.get_mut(index) {
                        ws.detached = Some(id);
                        ws.notes.push(format!("detached to window #{}", id.0));
                        if ws.notes.len() > 6 {
                            ws.notes.remove(0);
                        }
                    }
                }
                ctx.state.status =
                    format!("Detached workspace {} into window #{}", index + 1, id.0);
                Update::render()
            }
            MainMsg::Opened(_index, Err(err)) => {
                ctx.state.status = format!("Could not open window: {err}");
                Update::render()
            }
            MainMsg::Sync => Update::render(),
        }
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        let count = self.shared.borrow().workspaces.len();
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                ctx.state.selected = ctx.state.selected.saturating_sub(1);
                KeyUpdate::handled(Update::render())
            }
            KeyCode::Down | KeyCode::Char('j') => {
                ctx.state.selected = (ctx.state.selected + 1).min(count.saturating_sub(1));
                KeyUpdate::handled(Update::render())
            }
            KeyCode::Char('+') | KeyCode::Char('=') | KeyCode::Char(' ') => {
                let selected = ctx.state.selected;
                self.shared.borrow_mut().increment(selected, "main window");
                ctx.state.status = format!("Incremented workspace {} from main", selected + 1);
                KeyUpdate::handled(Update::render())
            }
            KeyCode::Char('d') => {
                let selected = ctx.state.selected;
                KeyUpdate::handled(self.detach_selected(selected, ctx))
            }
            KeyCode::Char('f') => {
                let selected = ctx.state.selected;
                let id = self.shared.borrow().workspaces[selected].detached;
                match id {
                    Some(id) => match ctx.host().focus_window(id) {
                        Ok(()) => {
                            ctx.state.status = format!("Focused window #{}", id.0);
                        }
                        Err(err) => {
                            ctx.state.status = format!("Focus failed: {err}");
                        }
                    },
                    None => {
                        ctx.state.status = String::from("Selected workspace is not detached");
                    }
                }
                KeyUpdate::handled(Update::render())
            }
            KeyCode::Char('r') => {
                let selected = ctx.state.selected;
                let id = self.shared.borrow().workspaces[selected].detached;
                match id {
                    Some(id) => match ctx.host().close_window(id) {
                        Ok(()) => {
                            self.shared
                                .borrow_mut()
                                .mark_reattached(selected, "re-attached from main");
                            ctx.state.status = format!(
                                "Re-attached workspace {} (closed win #{})",
                                selected + 1,
                                id.0
                            );
                        }
                        Err(err) => {
                            ctx.state.status = format!("Close failed: {err}");
                        }
                    },
                    None => {
                        ctx.state.status = String::from("Selected workspace is already attached");
                    }
                }
                KeyUpdate::handled(Update::render())
            }
            KeyCode::Char('q') => {
                ctx.quit();
                KeyUpdate::handled(Update::none())
            }
            _ => KeyUpdate::unhandled(Update::none()),
        }
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let shared = self.shared.borrow();
        let multi = ctx.host().supports_windows();
        let header = HStack::new()
            .gap(2)
            .height(Length::Px(1))
            .child(
                Text::new("MULTI-WINDOW WORKSPACES")
                    .style(Style::new().fg(Color::Rgb(205, 214, 244)).bold()),
            )
            .child(
                Text::new(if multi {
                    "host: multi-window"
                } else {
                    "host: single-window (terminal)"
                })
                .style(Style::new().fg(if multi {
                    Color::Rgb(166, 227, 161)
                } else {
                    Color::Rgb(249, 226, 175)
                })),
            );

        let mut list = VStack::new().gap(1).height(Length::Px(14));
        for (idx, ws) in shared.workspaces.iter().enumerate() {
            let selected = idx == ctx.state.selected;
            let badge = match ws.detached {
                Some(id) => format!("DETACHED · win #{}", id.0),
                None => String::from("ATTACHED"),
            };
            let border_color = if selected {
                ws.accent
            } else {
                Color::Rgb(88, 91, 112)
            };
            let title_prefix = if selected { "▸ " } else { "  " };
            let title_row = HStack::new()
                .gap(2)
                .height(Length::Px(1))
                .child(
                    Text::new(format!("{title_prefix}{}", ws.title))
                        .style(Style::new().fg(ws.accent).bold()),
                )
                .child(
                    Text::new(format!("count: {}", ws.counter))
                        .style(Style::new().fg(Color::Rgb(205, 214, 244)).bold()),
                )
                .child(
                    Text::new(badge).style(Style::new().fg(if ws.detached.is_some() {
                        Color::Rgb(166, 227, 161)
                    } else {
                        Color::Rgb(147, 153, 178)
                    })),
                );
            let latest = ws
                .notes
                .last()
                .map(|line| format!("  latest: {line}"))
                .unwrap_or_default();
            let card = VStack::new().child(title_row).child(
                Text::new(latest)
                    .height(Length::Px(1))
                    .style(Style::new().fg(Color::Rgb(166, 173, 200))),
            );
            list = list.child(
                Frame::new()
                    .height(Length::Px(4))
                    .border(true)
                    .style(Style::new().fg(border_color))
                    .child(card),
            );
        }

        let selected_ws = &shared.workspaces[ctx.state.selected];
        let mut notes = VStack::new();
        for note in &selected_ws.notes {
            notes = notes.child(
                Text::new(format!("• {note}"))
                    .height(Length::Px(1))
                    .style(Style::new().fg(Color::Rgb(205, 214, 244))),
            );
        }

        VStack::new()
            .padding(1)
            .gap(1)
            .child(header)
            .child(list)
            .child(
                Frame::new()
                    .height(Length::Flex(1))
                    .title(format!("Activity — {}", selected_ws.title))
                    .border(true)
                    .child(notes),
            )
            .child(
                Text::new(ctx.state.status.clone())
                    .height(Length::Px(1))
                    .style(Style::new().fg(Color::Rgb(147, 153, 178))),
            )
            .into()
    }
}

struct DetachedApp {
    shared: Rc<RefCell<SharedState>>,
    index: usize,
}

#[derive(Clone, Debug)]
enum DetachedMsg {
    Sync,
}

impl Component for DetachedApp {
    type Message = DetachedMsg;
    type Properties = ();
    type State = ();

    fn create_state(&self, (): &()) {}

    fn init(&mut self, ctx: &mut Context<Self>) -> Update {
        let mut shared = self.shared.borrow_mut();
        if let Some(ws) = shared.workspaces.get_mut(self.index) {
            ws.detached_link = Some(ctx.link().clone());
        }
        Update::none()
    }

    fn unmount(&mut self, _ctx: &mut Context<Self>) {
        self.shared
            .borrow_mut()
            .mark_reattached(self.index, "detached window closed");
    }

    fn update(&mut self, msg: DetachedMsg, _ctx: &mut Context<Self>) -> Update {
        match msg {
            DetachedMsg::Sync => Update::render(),
        }
    }

    fn on_close_requested(&mut self, ctx: &mut Context<Self>) -> Update {
        self.shared
            .borrow_mut()
            .mark_reattached(self.index, "window close requested");
        ctx.quit();
        Update::none()
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        match key.code {
            KeyCode::Char('+') | KeyCode::Char('=') | KeyCode::Char(' ') => {
                self.shared
                    .borrow_mut()
                    .increment(self.index, "detached window");
                KeyUpdate::handled(Update::render())
            }
            KeyCode::Char('r') | KeyCode::Char('q') => {
                self.shared
                    .borrow_mut()
                    .mark_reattached(self.index, "re-attached from detached window");
                ctx.quit();
                KeyUpdate::handled(Update::none())
            }
            _ => KeyUpdate::unhandled(Update::none()),
        }
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        let shared = self.shared.borrow();
        let ws = &shared.workspaces[self.index];
        let mut notes = VStack::new();
        for note in &ws.notes {
            notes = notes.child(
                Text::new(format!("• {note}"))
                    .height(Length::Px(1))
                    .style(Style::new().fg(Color::Rgb(205, 214, 244))),
            );
        }

        VStack::new()
            .padding(1)
            .gap(1)
            .child(
                HStack::new()
                    .gap(2)
                    .height(Length::Px(1))
                    .child(Text::new(ws.title).style(Style::new().fg(ws.accent).bold()))
                    .child(
                        Text::new("DETACHED · SHARED STATE")
                            .style(Style::new().fg(Color::Rgb(166, 227, 161)).bold()),
                    ),
            )
            .child(
                Frame::new()
                    .height(Length::Px(3))
                    .title("Shared Counter")
                    .border(true)
                    .style(Style::new().fg(ws.accent))
                    .child(
                        Text::new(format!(
                            " value = {}  (press + or Space to increment both windows)",
                            ws.counter
                        ))
                        .height(Length::Px(1))
                        .style(Style::new().fg(Color::Rgb(205, 214, 244)).bold()),
                    ),
            )
            .child(
                Frame::new()
                    .height(Length::Flex(1))
                    .title("Live Shared Activity")
                    .border(true)
                    .child(notes),
            )
            .child(
                Text::new("+ / Space increment · r / q re-attach and close this window")
                    .height(Length::Px(1))
                    .style(Style::new().fg(Color::Rgb(147, 153, 178))),
            )
            .into()
    }
}

fn main() -> tui_lipan::Result<()> {
    let auto_detach = std::env::args().any(|arg| arg == "--auto-detach");
    let shared = Rc::new(RefCell::new(SharedState::new()));
    App::new()
        .title("Workspaces — Main")
        .focus_policy(FocusPolicy::Auto)
        .mount(MainApp {
            shared,
            auto_detach,
        })
        .run()
}
