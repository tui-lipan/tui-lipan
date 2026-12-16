//! A simulated on-call shift. Run with `cargo run --example on_call`.
use std::time::Duration;
use tui_lipan::prelude::*;
use tui_lipan::{GraphNodePath, LogBuffer, LogFilterMode};

const BG: Color = Color::Rgb(12, 19, 30);
const PANEL: Color = Color::Rgb(18, 28, 43);
const LINE: Color = Color::Rgb(55, 74, 96);
const INK: Color = Color::Rgb(224, 233, 245);
const QUIET: Color = Color::Rgb(145, 164, 188);
const MINT: Color = Color::Rgb(94, 224, 196);
const BLUE: Color = Color::Rgb(133, 186, 255);
const GOLD: Color = Color::Rgb(255, 202, 119);
const RED: Color = Color::Rgb(255, 133, 137);
const SELECTED: Color = Color::Rgb(33, 66, 83);

struct Desk {
    automatic: bool,
}

struct Incident {
    id: u64,
    priority: u8,
    service: &'static str,
    alert: &'static str,
    dependencies: [&'static str; 2],
    owner: String,
    events: u64,
}

impl Incident {
    fn new(
        id: u64,
        priority: u8,
        service: &'static str,
        alert: &'static str,
        dependencies: [&'static str; 2],
        owner: &str,
    ) -> Self {
        Self {
            id,
            priority,
            service,
            alert,
            dependencies,
            owner: owner.to_owned(),
            events: 0,
        }
    }

    fn color(&self) -> Color {
        match self.priority {
            1 => RED,
            2 => GOLD,
            _ => BLUE,
        }
    }

    fn matches(&self, query: &str) -> bool {
        if query.is_empty() {
            return true;
        }
        let text = self.summary().to_lowercase();
        query.split_whitespace().all(|word| text.contains(word))
    }

    fn summary(&self) -> String {
        format!(
            "#{}  P{}  {:<11}  {:<18}",
            self.id, self.priority, self.service, self.alert
        )
    }
}

struct Edit {
    id: u64,
    owner: TextInput,
    invalid: bool,
}

struct State {
    incidents: Vec<Incident>,
    stream: LogBuffer,
    stream_cursor: Option<usize>,
    received: u64,
    filter: TextInput,
    selected: u64,
    column: ItemId,
    sort: TableSort,
    inspected: bool,
    path: GraphNodePath,
    edit: Option<Edit>,
}

impl State {
    fn append(&mut self) {
        let index = self.received as usize % self.incidents.len();
        let row = &mut self.incidents[index];
        row.events += 1;
        self.received += 1;
        let level = match row.priority {
            1 => LogLevel::Error,
            2 => LogLevel::Warn,
            _ => LogLevel::Info,
        };
        self.stream.push(LogEntry::new(
            level,
            format!(
                "{}{}  {}  ·  event {}",
                if row.priority == 1 { "" } else { " " },
                clock(self.received),
                row.summary(),
                row.events
            ),
        ));
    }

    fn rows(&self) -> Vec<&Incident> {
        let query = self.filter.text().to_lowercase();
        let mut rows: Vec<_> = self
            .incidents
            .iter()
            .filter(|r| r.matches(&query))
            .collect();
        rows.sort_by(|a, b| {
            let order = match &self.sort.column_id {
                ItemId::Text(id) => match id.as_ref() {
                    "level" => a.priority.cmp(&b.priority),
                    "service" => a.service.cmp(b.service),
                    "alert" => a.alert.cmp(b.alert),
                    "events" => a.events.cmp(&b.events),
                    "owner" => a.owner.cmp(&b.owner),
                    _ => a.id.cmp(&b.id),
                },
                _ => a.id.cmp(&b.id),
            };
            if self.sort.direction == TableSortDirection::Descending {
                order.reverse()
            } else {
                order
            }
        });
        rows
    }

    fn current(&self) -> Option<&Incident> {
        let query = self.filter.text().to_lowercase();
        self.incidents
            .iter()
            .find(|r| r.id == self.selected && r.matches(&query))
    }

    fn choose(&mut self, id: u64) {
        if self.selected != id {
            self.selected = id;
            self.path = GraphNodePath::root();
        }
    }
}

fn clock(events: u64) -> String {
    let seconds = (events * 2) % 86400;
    format!(
        "{:02}:{:02}:{:02}",
        (9 + seconds / 3600) % 24,
        seconds / 60 % 60,
        seconds % 60
    )
}

#[derive(Clone)]
enum Msg {
    Tick,
    Pause,
    Query(InputEvent),
    Clear,
    Queue,
    Cell(TableCellEvent, bool),
    Sort(TableHeaderEvent),
    Open,
    Browse(LogViewEvent),
    Event(LogViewEvent),
    Node(GraphNodeEvent),
    Edit,
    Owner(InputEvent),
    Save,
    Cancel,
}

fn next_tick(ctx: &Context<Desk>) -> Command {
    ctx.link()
        .command_after(Duration::from_secs(2), |link| link.send(Msg::Tick))
}

impl Component for Desk {
    type State = State;
    type Message = Msg;
    type Properties = ();

    fn create_state(&self, _: &()) -> State {
        let mut state = State {
            incidents: vec![
                Incident::new(
                    1842,
                    1,
                    "Checkout",
                    "Payment timeouts",
                    ["Ledger", "Cards"],
                    "Mira",
                ),
                Incident::new(
                    1841,
                    2,
                    "Inventory",
                    "Stale stock data",
                    ["Catalog", "Cache"],
                    "Diego",
                ),
                Incident::new(
                    1839,
                    2,
                    "Search",
                    "Slow queries",
                    ["Index", "Cache"],
                    "Jules",
                ),
                Incident::new(
                    1838,
                    3,
                    "Mail",
                    "Retries rising",
                    ["Queue", "Relay"],
                    "Alba",
                ),
                Incident::new(
                    1836,
                    1,
                    "Identity",
                    "Sign-in failures",
                    ["Tokens", "Users"],
                    "Noor",
                ),
                Incident::new(
                    1835,
                    3,
                    "Reports",
                    "Late export",
                    ["Store", "Worker"],
                    "Kai",
                ),
                Incident::new(
                    1832,
                    2,
                    "Shipping",
                    "Rate limit",
                    ["Carrier", "Labels"],
                    "June",
                ),
                Incident::new(
                    1831,
                    2,
                    "Gateway",
                    "Dropped requests",
                    ["Router", "Quota"],
                    "Ivo",
                ),
                Incident::new(
                    1829,
                    3,
                    "Catalog",
                    "Sync delayed",
                    ["Queue", "Assets"],
                    "Lin",
                ),
                Incident::new(
                    1826,
                    3,
                    "Billing",
                    "Duplicate notices",
                    ["Ledger", "Mail"],
                    "Aria",
                ),
                Incident::new(
                    1824,
                    2,
                    "Orders",
                    "Write latency",
                    ["Store", "Queue"],
                    "Mira",
                ),
                Incident::new(
                    1822,
                    3,
                    "Images",
                    "Missing previews",
                    ["Assets", "CDN"],
                    "Jules",
                ),
            ],
            stream: LogBuffer::new(180),
            stream_cursor: None,
            received: 0,
            filter: TextInput::default(),
            selected: 1842,
            column: "level".into(),
            sort: TableSort::new("level", TableSortDirection::Ascending),
            inspected: false,
            path: GraphNodePath::root(),
            edit: None,
        };
        for _ in 0..31 {
            state.append();
        }
        state
    }

    fn init(&mut self, ctx: &mut Context<Self>) -> Update {
        ctx.request_focus("queue");
        if self.automatic {
            Update::command_only(next_tick(ctx))
        } else {
            Update::none()
        }
    }

    fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
        let state = &mut ctx.state;
        match msg {
            Msg::Tick => {
                state.append();
                if self.automatic {
                    return Update::render_with_command(next_tick(ctx));
                }
            }
            Msg::Pause => {
                state.stream.set_paused(!state.stream.paused());
                state.stream_cursor = None;
            }
            Msg::Owner(event) => {
                if let Some(edit) = &mut state.edit {
                    event.apply_to(&mut edit.owner);
                    edit.invalid = false;
                }
            }
            Msg::Save => {
                let Some(edit) = &mut state.edit else {
                    return Update::none();
                };
                let name = edit.owner.text().trim();
                if name.is_empty() || name.chars().count() > 16 {
                    edit.invalid = true;
                    ctx.request_focus("owner");
                    return Update::render();
                }
                if let Some(row) = state.incidents.iter_mut().find(|row| row.id == edit.id) {
                    row.owner = name.to_owned();
                }
                state.edit = None;
                ctx.request_focus("map");
            }
            Msg::Cancel => {
                state.edit = None;
                ctx.request_focus("map");
            }
            _ if state.edit.is_some() => return Update::none(),
            Msg::Query(event) => {
                event.apply_to(&mut state.filter);
                if state.current().is_none()
                    && let Some(row) = state.rows().first()
                {
                    state.choose(row.id);
                }
                state.stream_cursor = None;
                state.inspected = false;
                state.path = GraphNodePath::root();
            }
            Msg::Clear => {
                state.filter = TextInput::default();
                state.stream_cursor = None;
                state.inspected = false;
                ctx.request_focus("queue");
            }
            Msg::Queue => {
                state.inspected = false;
                ctx.request_focus("queue");
            }
            Msg::Cell(event, open) => {
                let Some(ItemId::Number(id)) = event.row.id else {
                    return Update::none();
                };
                state.choose(id);
                state.column = event.column_id;
                state.inspected = open;
                if open {
                    ctx.request_focus("map");
                }
            }
            Msg::Sort(event) => {
                state.inspected = false;
                if let Some(sort) = event.sort {
                    state.sort = sort;
                }
                ctx.request_focus("queue");
            }
            Msg::Open => {
                let Some(id) = state.current().map(|r| r.id) else {
                    return Update::none();
                };
                state.choose(id);
                state.inspected = true;
                ctx.request_focus("map");
            }
            Msg::Browse(event) => {
                state.stream.set_paused(true);
                state.stream_cursor = Some(event.visible_index);
            }
            Msg::Event(event) => {
                // This simulation visits incidents in a fixed cycle. An entry number
                // keeps its meaning when the ring rolls or the displayed feed freezes.
                let Some(entry) = event.entry_id else {
                    return Update::none();
                };
                let row = &state.incidents[entry.number as usize % state.incidents.len()];
                if !row.matches(&state.filter.text().to_lowercase()) {
                    // Timestamp searches can match an event but no queue row.
                    state.filter = TextInput::default();
                    state.stream_cursor = None;
                }
                state.choose(row.id);
                state.inspected = true;
                ctx.request_focus("map");
            }
            Msg::Node(event) => {
                state.path = event.path;
                state.inspected = true;
            }
            Msg::Edit => {
                let Some(row) = state.current() else {
                    return Update::none();
                };
                let mut owner = TextInput::new(row.owner.clone());
                owner.select_all();
                let id = row.id;
                state.choose(id);
                state.inspected = true;
                state.edit = Some(Edit {
                    id,
                    owner,
                    invalid: false,
                });
                ctx.request_focus("owner");
            }
        }
        Update::render()
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        let action = match key.code {
            KeyCode::Esc if ctx.state.edit.is_some() => Msg::Cancel,
            KeyCode::Esc if ctx.state.inspected => Msg::Queue,
            KeyCode::Esc => Msg::Clear,
            _ if ctx.state.edit.is_some() || ctx.has_focus_within_key("filter") => {
                return KeyUpdate::unhandled(Update::none());
            }
            KeyCode::Char('/') => {
                ctx.state.inspected = false;
                ctx.request_focus("filter");
                return KeyUpdate::handled(Update::render());
            }
            KeyCode::Char('e') => Msg::Edit,
            KeyCode::Char('p') => Msg::Pause,
            KeyCode::Char('q') => {
                ctx.quit();
                return KeyUpdate::handled(Update::none());
            }
            _ => return KeyUpdate::unhandled(Update::none()),
        };
        KeyUpdate::handled(self.update(action, ctx))
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        workspace(ctx)
    }
}

fn action(
    ctx: &Context<Desk>,
    key: &'static str,
    label: &'static str,
    msg: Msg,
    primary: bool,
) -> Element {
    let (fg, bg) = if primary { (BG, MINT) } else { (INK, LINE) };
    Button::new(label)
        .variant(ButtonVariant::Filled)
        .padding((0, 1))
        .style(Style::new().fg(fg).bg(bg).bold())
        .hover_style(Style::new().fg(BG).bg(BLUE))
        .focus_style(Style::new().fg(BG).bg(GOLD))
        .on_click(ctx.link().callback(move |_| msg.clone()))
        .key(key)
        .automation_id(key)
}

fn panel(title: &str, active: bool) -> Frame {
    Frame::new()
        .border(true)
        .border_style(BorderStyle::Rounded)
        .title(format!(" {title} "))
        .title_style(Style::new().fg(if active { MINT } else { INK }).bold())
        .style(Style::new().fg(if active { MINT } else { LINE }).bg(PANEL))
        .padding((0, 1))
}

fn workspace(ctx: &Context<Desk>) -> Element {
    let state = &ctx.state;
    let (w, h) = (ctx.viewport().w, ctx.viewport().h);
    let split = w >= 100;
    let compact = h < 24 || w < 40;
    let paused = state.stream.paused();
    let mut banner = HStack::new()
        .height(Length::Px(1))
        .child(Text::from_spans([
            Span::new(" ON CALL ").fg(BG).bg(MINT).bold(),
            Span::new(if w >= 62 { "  Incident desk" } else { "" })
                .fg(INK)
                .bold(),
            Span::new(if w >= 85 {
                "   /   Production simulation"
            } else {
                ""
            })
            .fg(QUIET),
        ]))
        .child(Spacer::new());
    if w >= 48 {
        banner = banner.child(Text::from_spans([
            Span::new(format!("{} events   ", state.received)).fg(QUIET),
            Span::new(if paused { "● PAUSED  " } else { "● LIVE  " })
                .fg(if paused { GOLD } else { MINT })
                .bold(),
            Span::new(clock(state.received)).fg(INK),
        ]));
    }
    let mut tools = HStack::new().gap(1).height(Length::Px(1));
    if state.edit.is_some() {
        tools = tools
            .child(Text::new(" Editing assignment").style(Style::new().fg(GOLD)))
            .child(Spacer::new());
    } else {
        tools = tools.child(
            Input::new("")
                .bind(&state.filter)
                .prefix(" /  ")
                .prefix_style(Style::new().fg(MINT).bold())
                .placeholder(if w > 60 {
                    "Filter by service, priority or alert"
                } else {
                    "Filter"
                })
                .placeholder_style(Style::new().fg(QUIET))
                .border(false)
                .style(Style::new().bg(PANEL).fg(INK))
                .focus_style(Style::new().bg(SELECTED).fg(INK))
                .height(Length::Px(1))
                .width(Length::Flex(1))
                .on_change(ctx.link().callback(Msg::Query))
                .on_submit(ctx.link().callback(|_| Msg::Queue))
                .key("filter")
                .automation_id("filter"),
        );
        if !state.filter.text().is_empty() {
            tools = tools.child(action(ctx, "clear", "Clear", Msg::Clear, false));
        }
        if state.inspected {
            tools = tools.child(action(ctx, "back", "Back", Msg::Queue, false));
        } else if state.current().is_some() {
            tools = tools.child(action(ctx, "open", "Open", Msg::Open, true));
        }
    }
    tools = tools.child(action(
        ctx,
        "pause",
        if paused { "Resume" } else { "Pause" },
        Msg::Pause,
        false,
    ));
    let main = if split {
        HStack::new()
            .gap(1)
            .child(queue(ctx))
            .child(details(ctx, compact).width(Length::Px(40)))
            .into()
    } else if state.inspected {
        details(ctx, compact).into()
    } else {
        queue(ctx)
    };
    // Spend extra height on real events once the whole queue fits.
    let stream_height = if h >= 20 {
        h.saturating_sub(22).clamp(6, h / 2)
    } else {
        4
    };
    let mut desk = VStack::new()
        .style(Style::new().bg(BG).fg(INK))
        .padding((0, 1))
        .child(banner);
    if h >= 26 {
        desk = desk.child(Spacer::new().height(Length::Px(1)));
    }
    desk = desk.child(tools).child(main);
    if h >= 18 {
        let title = if paused {
            "Event stream   /   Frozen snapshot"
        } else {
            "Event stream"
        };
        let stream = LogView::new()
            .buffer(&state.stream)
            .filter(state.filter.text().trim().to_owned())
            .filter_mode(LogFilterMode::Substring)
            .auto_follow(true)
            .paused(paused)
            .selected(state.stream_cursor.unwrap_or(usize::MAX))
            .on_select(ctx.link().callback(Msg::Browse))
            .item_hover_style(Style::new().bg(LINE))
            .show_level(true)
            .style(Style::new().bg(PANEL).fg(QUIET))
            .border(false)
            .info_style(Style::new().fg(BLUE))
            .warn_style(Style::new().fg(GOLD))
            .error_style(Style::new().fg(RED))
            .match_style(Style::new().fg(BG).bg(GOLD))
            .selection_style(Style::new().fg(INK).bg(SELECTED))
            .unfocused_selection_style(Style::new().fg(INK))
            .empty_text("No matching events")
            .empty_text_style(Style::new().fg(QUIET))
            .on_activate(ctx.link().callback(Msg::Event))
            .key("stream");
        desk = desk.child(
            panel(title, ctx.has_focus_within_key("stream"))
                .height(Length::Px(stream_height))
                .child(stream),
        );
    }
    let help = if state.edit.is_some() {
        "Enter  Save     Esc  Cancel"
    } else if state.inspected && w < 64 {
        "Arrows Explore   E Edit   Esc Back"
    } else if state.inspected {
        "Arrows  Explore dependencies     E  Edit owner     Esc  Back"
    } else if ctx.has_focus_within_key("stream") {
        "Arrows  Browse     Enter  Open incident     P  Pause / resume"
    } else if w < 52 {
        "/ Filter  Enter Open  E Edit  Q Quit"
    } else if w < 76 {
        "/ Filter   Enter Open   E Edit   P Pause   Q Quit"
    } else if w < 109 {
        "/ Filter  Arrows Move  Ctrl+Enter Sort  Enter Open  E Edit  P Pause  Q Quit"
    } else {
        "/  Filter     Arrows  Move     Ctrl+Enter  Sort     Enter  Open     E  Edit owner     P  Pause     Q  Quit"
    };
    desk.child(
        Text::new(help)
            .height(Length::Px(1))
            .style(Style::new().fg(QUIET)),
    )
    .into()
}

fn queue(ctx: &Context<Desk>) -> Element {
    let state = &ctx.state;
    let rows = state.rows();
    let title = format!(
        "Incidents   /   {} of {}",
        rows.len(),
        state.incidents.len()
    );
    let selected = state.current().map(|r| ItemId::from(r.id));
    let body = if rows.is_empty() {
        Text::new("No incidents match. Clear the filter to see all records.")
            .style(Style::new().fg(QUIET))
            .into()
    } else {
        Table::new()
            .columns([
                TableColumn::new("id", "ID")
                    .sortable(true)
                    .width(ColumnWidth::Fixed(6)),
                TableColumn::new("level", "Sev")
                    .sortable(true)
                    .width(ColumnWidth::Fixed(5)),
                TableColumn::new("service", "Service")
                    .sortable(true)
                    .width(ColumnWidth::Fixed(12)),
                TableColumn::new("alert", "Alert")
                    .sortable(true)
                    .min_width(16),
                TableColumn::new("events", "Events")
                    .sortable(true)
                    .width(ColumnWidth::Fixed(8)),
                TableColumn::new("owner", "Owner")
                    .sortable(true)
                    .width(ColumnWidth::Fixed(10)),
            ])
            .column_spacing(1)
            .pinned_columns(1)
            .rows(rows.iter().map(|r| {
                TableRow::new([
                    TableCell::new(format!("#{}", r.id)).style(Style::new().fg(QUIET)),
                    TableCell::new(format!("P{}", r.priority))
                        .style(Style::new().bold().fg(r.color())),
                    TableCell::new(r.service).style(Style::new().bold()),
                    TableCell::new(r.alert),
                    TableCell::new(format!("{:>5}", r.events)).style(Style::new().fg(BLUE)),
                    TableCell::new(r.owner.clone()).style(Style::new().fg(QUIET)),
                ])
                .id(r.id)
                .style(if selected == Some(ItemId::from(r.id)) {
                    Style::new().bg(SELECTED)
                } else {
                    Style::new()
                })
            }))
            .selected_id(selected)
            .cursor_column(state.column.clone())
            .sort(state.sort.clone())
            .row_style_full_width(true)
            .header_style(Style::new().fg(MINT).bold())
            .style(Style::new().bg(PANEL).fg(INK))
            .selection_style(Style::new().bg(SELECTED))
            .cursor_style(Style::new().bg(MINT).fg(BG).bold())
            .item_hover_style(Style::new().bg(LINE))
            .scrollbar(true)
            .border(false)
            .on_header_activate(ctx.link().callback(Msg::Sort))
            .on_cell_select(ctx.link().callback(|cell| Msg::Cell(cell, false)))
            .on_cell_activate(ctx.link().callback(|cell| Msg::Cell(cell, true)))
            .focusable(state.edit.is_none())
            .key("queue")
            .automation_id("queue")
    };
    panel(&title, ctx.has_focus_within_key("queue"))
        .child(body)
        .into()
}

fn details(ctx: &Context<Desk>, compact: bool) -> Frame {
    let state = &ctx.state;
    let Some(row) = state.current() else {
        return panel("Record", false)
            .child(Text::new("Select a matching incident").style(Style::new().fg(QUIET)));
    };
    let active = ctx.has_focus_within_key("map") || state.edit.is_some();
    let [first, second] = row.dependencies;
    let graph = Graph::new()
        .root(
            GraphNode::new(row.service)
                .style(Style::new().fg(row.color()).bold())
                .child(GraphNode::new(first))
                .child(GraphNode::new(second)),
        )
        .direction(GraphDirection::TopDown)
        .gap_x(4)
        .gap_y(1)
        .node_padding((0, 1))
        .node_border(!compact)
        .node_border_style(BorderStyle::Rounded)
        .style(Style::new().bg(PANEL))
        .node_style(Style::new().fg(BLUE))
        .edge_style(Style::new().fg(QUIET))
        .node_hover_style(Style::new().fg(INK).bg(LINE))
        .node_focus_style(Style::new().fg(BG).bg(MINT).bold())
        .focus_path(state.path.clone())
        .on_node_focus(ctx.link().callback(Msg::Node))
        .on_node_click(ctx.link().callback(Msg::Node))
        .height(Length::Px(if compact { 3 } else { 7 }))
        .width(Length::Flex(1))
        .border(false)
        .key("map")
        .automation_id("map");
    let status = match state.path.segments() {
        [0] => format!("{first}   /   Elevated retries"),
        [1] => format!("{second}   /   Healthy"),
        _ => format!("{}   /   {} events", row.service, row.events),
    };
    let mut content = VStack::new().style(Style::new().bg(PANEL).fg(INK)).child(
        Text::from_spans([
            Span::new(format!(" P{} ", row.priority))
                .fg(BG)
                .bg(row.color())
                .bold(),
            Span::new(format!("  {}", row.alert)).fg(INK).bold(),
        ])
        .height(Length::Px(1)),
    );
    if !compact && ctx.viewport().h >= 26 {
        content = content.child(Spacer::new().height(Length::Px(1)));
    }
    content = content
        .child(
            Text::new("DEPENDENCIES")
                .style(Style::new().fg(QUIET))
                .height(Length::Px(1)),
        )
        .child(graph)
        .child(
            Text::new(status)
                .style(Style::new().fg(MINT))
                .height(Length::Px(1)),
        )
        .child(Spacer::new());
    if let Some(edit) = &state.edit {
        content = content.child(
            Input::new("")
                .bind(&edit.owner)
                .prefix("Owner  ")
                .border(false)
                .style(Style::new().bg(LINE).fg(INK))
                .height(Length::Px(1))
                .on_change(ctx.link().callback(Msg::Owner))
                .on_submit(ctx.link().callback(|_| Msg::Save))
                .key("owner")
                .automation_id("owner"),
        );
        if edit.invalid {
            content = content.child(
                Text::new("Use 1 to 16 characters")
                    .height(Length::Px(1))
                    .style(Style::new().fg(RED)),
            );
        }
        content = content.child(
            HStack::new()
                .gap(1)
                .height(Length::Px(1))
                .child(action(ctx, "save", "Save", Msg::Save, true))
                .child(action(ctx, "cancel", "Cancel", Msg::Cancel, false)),
        );
    } else {
        content = content.child(
            HStack::new()
                .height(Length::Px(1))
                .child(Text::from_spans([
                    Span::new("Owner   ").fg(QUIET),
                    Span::new(row.owner.clone()).fg(INK).bold(),
                ]))
                .child(Spacer::new())
                .child(action(ctx, "edit", "Edit owner", Msg::Edit, false)),
        );
    }
    panel(&format!("Record   /   #{}", row.id), active).child(content)
}

fn main() -> Result<()> {
    App::new()
        .title("On call")
        .background(BG)
        .mount(Desk { automatic: true })
        .run()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tui_lipan::TestBackend;
    use tui_lipan::core::event::{MouseButton, MouseKind};

    fn mount(width: u16, height: u16) -> TestBackend<Desk> {
        let mut b = TestBackend::new_with_viewport(
            Desk { automatic: false },
            Rect {
                x: 0,
                y: 0,
                w: width,
                h: height,
            },
        );
        b.render();
        assert_eq!(b.focused_key(), Some(&Key::from("queue")));
        b
    }

    fn key(b: &mut TestBackend<Desk>, code: KeyCode) {
        b.send_key(KeyEvent::new(code, KeyMods::NONE)).unwrap();
        b.pump().unwrap();
        b.render();
    }

    fn click(b: &mut TestBackend<Desk>, key: &'static str, x: u16, y: u16) {
        let rect = b.rect_of_key(&Key::from(key)).unwrap();
        assert!(x < rect.w && y < rect.h, "{key} is clipped at {rect:?}");
        for kind in [
            MouseKind::Down(MouseButton::Left),
            MouseKind::Up(MouseButton::Left),
        ] {
            b.send_mouse(MouseEvent {
                x: rect.x as u16 + x,
                y: rect.y as u16 + y,
                kind,
                mods: KeyMods::NONE,
            })
            .unwrap();
            b.pump().unwrap();
            b.render();
        }
    }

    #[test]
    fn filter_sort_inspect_and_edit_while_events_arrive() {
        let mut b = mount(80, 24);
        key(&mut b, KeyCode::Char('/'));
        b.send_text("P1").unwrap();
        b.pump().unwrap();
        b.render();
        key(&mut b, KeyCode::Enter);
        assert_eq!(b.state().rows().len(), 2);
        key(&mut b, KeyCode::Down);
        assert_eq!(b.state().selected, 1836);
        key(&mut b, KeyCode::Right);
        b.send_key(KeyEvent::new(KeyCode::Enter, KeyMods::CTRL))
            .unwrap();
        b.pump().unwrap();
        b.render();
        assert_eq!(b.state().sort.column_id, ItemId::from("service"));
        key(&mut b, KeyCode::Enter);
        assert_eq!(b.focused_key(), Some(&Key::from("map")));
        key(&mut b, KeyCode::Down);
        assert_eq!(b.state().path.segments(), &[0]);
        key(&mut b, KeyCode::Char('e'));
        assert_eq!(b.focused_key(), Some(&Key::from("owner")));
        key(&mut b, KeyCode::Backspace);
        key(&mut b, KeyCode::Enter);
        assert!(b.state().edit.as_ref().unwrap().invalid);
        b.send_text("Rin").unwrap();
        b.pump().unwrap();
        let before = b.state().current().unwrap().events;
        for _ in 0..12 {
            b.dispatch(Msg::Tick).unwrap();
        }
        b.render();
        assert_eq!(b.state().current().unwrap().events, before + 1);
        key(&mut b, KeyCode::Enter);
        assert_eq!(b.state().current().unwrap().owner, "Rin");
        assert_eq!(b.state().selected, 1836);
        assert_eq!(b.focused_key(), Some(&Key::from("map")));
        key(&mut b, KeyCode::Esc);
        assert_eq!(b.focused_key(), Some(&Key::from("queue")));
    }

    #[test]
    fn sorting_by_event_count_keeps_the_draft_on_the_record_that_moved() {
        let mut b = mount(120, 30);
        for _ in 0..3 {
            key(&mut b, KeyCode::Right);
        }
        b.send_key(KeyEvent::new(KeyCode::Enter, KeyMods::CTRL))
            .unwrap();
        b.pump().unwrap();
        b.render();
        key(&mut b, KeyCode::Home);
        let id = b.state().selected;
        assert_eq!(b.state().rows()[0].id, id);
        key(&mut b, KeyCode::Char('e'));
        b.send_text("Sol").unwrap();
        b.pump().unwrap();
        b.dispatch(Msg::Tick).unwrap();
        b.render();
        assert_ne!(b.state().rows()[0].id, id);
        key(&mut b, KeyCode::Enter);
        let saved = b.state().current().unwrap();
        assert_eq!(saved.id, id);
        assert_eq!(saved.owner, "Sol");
    }

    #[test]
    fn a_frozen_event_opens_the_original_incident_after_rollover() {
        let mut b = mount(120, 30);
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        let line = loop {
            let frame = b.capture_frame().to_fixed_grid_lines();
            if let Some(y) = frame
                .iter()
                .position(|row| row.contains("09:01:00") && row.contains("#1835"))
            {
                break y as u16;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the initial event stream failed to load"
            );
            b.settle(Duration::from_millis(16)).unwrap();
        };
        let stream = b.rect_of_key(&Key::from("stream")).unwrap();
        click(&mut b, "stream", 5, line - stream.y as u16);
        assert!(b.state().stream.paused());
        for _ in 0..195 {
            b.state_mut().append();
        }
        b.render();
        key(&mut b, KeyCode::Enter);
        assert_eq!(b.state().current().unwrap().id, 1835);
        assert_eq!(b.focused_key(), Some(&Key::from("map")));
    }

    #[test]
    fn pointer_assignment_survives_sort_and_cancel_while_stream_snapshot_is_paused() {
        let mut b = mount(120, 30);
        click(&mut b, "queue", 14, 0);
        assert_eq!(b.state().sort.column_id, ItemId::from("service"));
        click(&mut b, "queue", 14, 1);
        assert_eq!(b.state().selected, 1826);
        click(&mut b, "open", 1, 0);
        click(&mut b, "edit", 1, 0);
        b.send_text("Rae").unwrap();
        b.pump().unwrap();
        b.render();
        click(&mut b, "save", 1, 0);
        assert_eq!(b.state().current().unwrap().owner, "Rae");
        click(&mut b, "pause", 1, 0);
        let frozen = b.state().stream.snapshot();
        click(&mut b, "edit", 1, 0);
        key(&mut b, KeyCode::Char('X'));
        b.dispatch(Msg::Tick).unwrap();
        b.render();
        click(&mut b, "cancel", 1, 0);
        assert_eq!(b.state().current().unwrap().owner, "Rae");
        assert_eq!(b.state().stream.snapshot(), frozen);
        click(&mut b, "pause", 1, 0);
        assert_ne!(b.state().stream.snapshot(), frozen);
    }
}
