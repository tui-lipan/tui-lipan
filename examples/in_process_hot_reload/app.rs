use std::path::PathBuf;
use std::time::{Duration, Instant};

use tui_lipan::prelude::*;
use tui_lipan::{ChoiceEvent, FileChange, WatchedFile};

use super::spec::{ControlSlot, Orientation, ViewSpec};

/// How this build notices saves, shown in telemetry.
pub fn watcher_backend_name() -> &'static str {
    if cfg!(any(feature = "file-tree-watch", feature = "theme-reload")) {
        "notify"
    } else {
        "poll"
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Priority {
    High,
    Medium,
    Low,
}

impl Priority {
    pub fn tag(self) -> &'static str {
        match self {
            Self::High => "P1",
            Self::Medium => "P2",
            Self::Low => "P3",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskItem {
    pub id: u64,
    pub title: String,
    pub owner: String,
    pub priority: Priority,
    pub done: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LabProps {
    pub spec_path: PathBuf,
    pub debounce: Duration,
    pub retry_for: Duration,
    pub watch_enabled: bool,
}

impl Default for LabProps {
    fn default() -> Self {
        Self {
            spec_path: PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("examples/assets/in_process_hot_reload.json"),
            debounce: Duration::from_millis(15),
            retry_for: Duration::from_millis(150),
            watch_enabled: true,
        }
    }
}

pub struct LabState {
    pub pid: u32,
    pub view: WatchedFile<ViewSpec>,
    pub spec_revision: u64,
    pub rejected_edits: u64,
    pub apply_duration: Duration,
    pub tasks: Vec<TaskItem>,
    pub next_task_id: u64,
    pub selected_task: Option<ItemId>,
    pub draft: TextInput,
    pub only_open: bool,
    pub interaction_count: u64,
}

impl LabState {
    fn new(props: &LabProps) -> Self {
        let tasks = vec![
            TaskItem {
                id: 101,
                title: "Preserve typed task queue across JSON edits".to_string(),
                owner: "runtime".to_string(),
                priority: Priority::High,
                done: true,
            },
            TaskItem {
                id: 102,
                title: "Keep focus key when layout flips horizontal/vertical".to_string(),
                owner: "focus".to_string(),
                priority: Priority::High,
                done: false,
            },
            TaskItem {
                id: 103,
                title: "Retain Input cursor & selection anchor mid-edit".to_string(),
                owner: "editor".to_string(),
                priority: Priority::Medium,
                done: false,
            },
            TaskItem {
                id: 104,
                title: "Reject invalid or half-written JSON without losing state".to_string(),
                owner: "watcher".to_string(),
                priority: Priority::Medium,
                done: false,
            },
            TaskItem {
                id: 105,
                title: "Measure save-to-frame latency vs lipan dev rebuild".to_string(),
                owner: "bench".to_string(),
                priority: Priority::Low,
                done: false,
            },
        ];

        Self {
            pid: std::process::id(),
            view: WatchedFile::new(&props.spec_path, ViewSpec::default(), ViewSpec::parse_json)
                .debounce(props.debounce)
                .retry_for(props.retry_for),
            spec_revision: 0,
            rejected_edits: 0,
            apply_duration: Duration::ZERO,
            tasks,
            next_task_id: 106,
            selected_task: Some(ItemId::from(102u64)),
            draft: TextInput::new("typed rust draft"),
            only_open: false,
            interaction_count: 0,
        }
    }

    pub fn visible_tasks(&self) -> Vec<&TaskItem> {
        self.tasks
            .iter()
            .filter(|task| !self.only_open || !task.done)
            .collect()
    }

    pub fn completed_ratio(&self) -> f64 {
        if self.tasks.is_empty() {
            return 0.0;
        }
        let done = self.tasks.iter().filter(|task| task.done).count();
        done as f64 / self.tasks.len() as f64
    }

    fn load_view(&mut self) {
        self.view.load();
        self.record_reload(Duration::ZERO);
    }

    fn record_reload(&mut self, apply_duration: Duration) {
        if self.view.error().is_some() {
            self.rejected_edits = self.rejected_edits.saturating_add(1);
        } else {
            self.spec_revision = self.spec_revision.saturating_add(1);
            self.apply_duration = apply_duration;
        }
    }

    fn selected_task_mut(&mut self) -> Option<&mut TaskItem> {
        let selected = self.selected_task.as_ref()?;
        self.tasks
            .iter_mut()
            .find(|task| ItemId::from(task.id) == *selected)
    }

    fn ensure_selection_visible(&mut self) {
        let visible_ids: Vec<ItemId> = self
            .visible_tasks()
            .into_iter()
            .map(|task| ItemId::from(task.id))
            .collect();
        if let Some(current) = &self.selected_task
            && visible_ids.contains(current)
        {
            return;
        }
        self.selected_task = visible_ids.into_iter().next();
    }
}

#[derive(Clone, Debug)]
pub enum Msg {
    SelectTask(ChoiceEvent),
    DraftChanged(InputEvent),
    AddTask,
    ToggleSelectedDone,
    ClearDraft,
    ToggleOnlyOpen(bool),
    ManualReload,
    View(FileChange<ViewSpec>),
    Quit,
}

pub struct HotReloadLab;

impl Component for HotReloadLab {
    type Properties = LabProps;
    type State = LabState;
    type Message = Msg;

    fn create_state(&self, props: &Self::Properties) -> Self::State {
        LabState::new(props)
    }

    fn init(&mut self, ctx: &mut Context<Self>) -> Update {
        ctx.state.load_view();
        if !ctx.props.watch_enabled {
            return Update::full();
        }
        Update::full_with_command(ctx.state.view.watch(ctx.link(), Msg::View))
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        if key.code == KeyCode::Esc
            || (key.mods.ctrl && matches!(key.code, KeyCode::Char('q') | KeyCode::Char('Q')))
        {
            ctx.link().send(Msg::Quit);
            return KeyUpdate::handled(Update::none());
        }
        if key.mods.ctrl && matches!(key.code, KeyCode::Char('r') | KeyCode::Char('R')) {
            ctx.link().send(Msg::ManualReload);
            return KeyUpdate::handled(Update::none());
        }
        KeyUpdate::unhandled(Update::none())
    }

    fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
        match msg {
            Msg::SelectTask(event) => {
                if let Some(id) = event.id {
                    ctx.state.selected_task = Some(id);
                } else if let Some(task) = ctx.state.visible_tasks().get(event.index) {
                    ctx.state.selected_task = Some(ItemId::from(task.id));
                }
                ctx.state.interaction_count = ctx.state.interaction_count.saturating_add(1);
                Update::render()
            }
            Msg::DraftChanged(event) => {
                event.apply_to(&mut ctx.state.draft);
                ctx.state.interaction_count = ctx.state.interaction_count.saturating_add(1);
                Update::render()
            }
            Msg::AddTask => {
                let title = ctx.state.draft.text().trim().to_string();
                if title.is_empty() {
                    return Update::none();
                }
                let id = ctx.state.next_task_id;
                ctx.state.next_task_id = ctx.state.next_task_id.saturating_add(1);
                ctx.state.tasks.push(TaskItem {
                    id,
                    title,
                    owner: "local".to_string(),
                    priority: Priority::Medium,
                    done: false,
                });
                ctx.state.selected_task = Some(ItemId::from(id));
                ctx.state.draft.clear();
                ctx.state.interaction_count = ctx.state.interaction_count.saturating_add(1);
                ctx.request_focus("draft");
                Update::render()
            }
            Msg::ToggleSelectedDone => {
                if let Some(task) = ctx.state.selected_task_mut() {
                    task.done = !task.done;
                    ctx.state.interaction_count = ctx.state.interaction_count.saturating_add(1);
                    ctx.state.ensure_selection_visible();
                    Update::render()
                } else {
                    Update::none()
                }
            }
            Msg::ClearDraft => {
                ctx.state.draft.clear();
                ctx.state.interaction_count = ctx.state.interaction_count.saturating_add(1);
                ctx.request_focus("draft");
                Update::render()
            }
            Msg::ToggleOnlyOpen(only_open) => {
                ctx.state.only_open = only_open;
                ctx.state.ensure_selection_visible();
                ctx.state.interaction_count = ctx.state.interaction_count.saturating_add(1);
                Update::render()
            }
            Msg::ManualReload => {
                ctx.state.load_view();
                Update::full()
            }
            Msg::View(change) => {
                let start = Instant::now();
                if !ctx.state.view.apply(change) {
                    return Update::none();
                }
                ctx.state.record_reload(start.elapsed());
                if let Some(error) = ctx.state.view.error() {
                    let toast = Toast::new(error.to_string()).title(Some("Hot Reload Rejected"));
                    ctx.toast().push(toast);
                }
                Update::full()
            }
            Msg::Quit => {
                ctx.quit();
                Update::none()
            }
        }
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let spec = ctx.state.view.value();
        let theme = spec.resolve_theme();
        let border_enabled = spec.chrome.border_style.border_enabled();
        let border_style = spec.chrome.border_style.to_border_style();

        let header = build_header(&ctx.state, &theme);
        let error_banner = build_error_banner(&ctx.state, &theme, border_enabled, border_style);
        let list_pane = build_task_list_pane(ctx, &theme, border_enabled, border_style);
        let detail_pane = build_controls_pane(ctx, &theme, border_enabled, border_style);
        let workspace = build_workspace(spec, list_pane, detail_pane);

        let mut root = VStack::new().padding(spec.layout.padding).child(header);

        if let Some(banner) = error_banner {
            root = root.child(banner);
        }

        root = root.child(workspace);

        if spec.layout.show_metrics_bar {
            root = root.child(build_metrics_bar(
                &ctx.state,
                &theme,
                border_enabled,
                border_style,
            ));
        }

        if spec.layout.show_footer {
            root = root.child(build_footer(&theme));
        }

        ThemeProvider::new(theme).child(root).into()
    }
}

fn horizontal_padding() -> Padding {
    Padding {
        left: 1,
        right: 1,
        top: 0,
        bottom: 0,
    }
}

fn build_header(state: &LabState, theme: &Theme) -> Element {
    let spec = state.view.value();
    let mut title_row = HStack::new()
        .gap(1)
        .height(Length::Auto)
        .child(Text::new(spec.title.clone()).style(theme.accent.bold()));

    if let Some(badge) = spec
        .controls
        .badge_text
        .as_deref()
        .filter(|text| !text.trim().is_empty())
    {
        title_row = title_row.child(
            Text::new(format!("[{badge}]")).style(Style::new().fg(theme.status.success).bold()),
        );
    }

    let status_text = if state.view.error().is_some() {
        Text::new(format!(
            "PID {}  rev {}  [last edit rejected]",
            state.pid, state.spec_revision
        ))
        .style(Style::new().fg(theme.status.error).bold())
    } else {
        Text::new(format!(
            "PID {}  rev {}  theme:{}",
            state.pid, state.spec_revision, spec.theme.preset
        ))
        .style(Style::new().fg(theme.status.info))
    };

    title_row = title_row.child(status_text);

    let mut column = VStack::new().height(Length::Auto).child(title_row);
    if !spec.subtitle.trim().is_empty() {
        column = column.child(Text::new(spec.subtitle.clone()).style(theme.muted));
    }
    column.into()
}

fn build_error_banner(
    state: &LabState,
    theme: &Theme,
    border_enabled: bool,
    border_style: BorderStyle,
) -> Option<Element> {
    let error = state.view.error()?;
    let retry_note = if error.retries() > 0 {
        format!(" (after {} transient retries)", error.retries())
    } else {
        String::new()
    };
    let text = format!(
        "Keeping rev {} active — rejected edit{retry_note}: {error}",
        state.spec_revision
    );
    Some(
        Frame::new()
            .title("Invalid Spec Edit (Last Good Retained)")
            .border(border_enabled)
            .border_style(border_style)
            .height(Length::Auto)
            .padding(horizontal_padding())
            .style(Style::new().fg(theme.status.error))
            .child(
                Text::new(text)
                    .style(Style::new().fg(theme.status.error).bold())
                    .automation_id("error-banner")
                    .key("error-banner"),
            )
            .into(),
    )
}

fn build_task_list_pane(
    ctx: &Context<HotReloadLab>,
    theme: &Theme,
    border_enabled: bool,
    border_style: BorderStyle,
) -> Frame {
    let spec = ctx.state.view.value();
    let visible = ctx.state.visible_tasks();
    let list_focused = ctx.has_focus_within_key("task-list");

    let items: Vec<ListItem> = visible
        .iter()
        .map(|task| {
            let mark = if task.done { "[x]" } else { "[ ]" };
            let label = format!("{mark} {} {}", task.priority.tag(), task.title);
            let mut item = ListItem::new(label).id(ItemId::from(task.id));
            if !spec.chrome.dense_rows {
                item = item
                    .description(format!("#{} · {}", task.id, task.owner))
                    .primary_truncate_description_first(true)
                    .primary_description_gap(1);
            }
            item
        })
        .collect();

    let title = format!("{} ({})", spec.chrome.list_title, items.len());
    let mut frame = Frame::new()
        .title(title)
        .border(border_enabled)
        .border_style(border_style)
        .padding(horizontal_padding())
        .child(
            List::new()
                .items(items)
                .selected_id(ctx.state.selected_task.clone())
                .on_select_id(ctx.link().callback(Msg::SelectTask))
                .border(false)
                .automation_id("task-list")
                .key("task-list"),
        );

    if list_focused {
        frame = frame.style(theme.focus);
    }

    frame
}

fn build_controls_pane(
    ctx: &Context<HotReloadLab>,
    theme: &Theme,
    border_enabled: bool,
    border_style: BorderStyle,
) -> Frame {
    let spec = ctx.state.view.value();
    let button_variant = spec.chrome.button_variant.to_button_variant();
    let detail_focused = ctx.has_focus_within_key("controls-pane");
    let mut stack = VStack::new();

    for slot in &spec.controls.order {
        match slot {
            ControlSlot::Draft => {
                let mut input = Input::bound(&ctx.state.draft)
                    .placeholder(spec.controls.draft_placeholder.clone())
                    .border_style(border_style)
                    .on_change(ctx.link().callback(Msg::DraftChanged))
                    .on_submit(ctx.link().callback(|_| Msg::AddTask));
                if let Some(prefix) = spec
                    .controls
                    .draft_prefix
                    .as_deref()
                    .filter(|p| !p.is_empty())
                {
                    input = input.prefix(prefix.to_string());
                }
                stack = stack.child(input.automation_id("draft").key("draft"));
            }
            ControlSlot::Actions => {
                let actions = HStack::new()
                    .gap(1)
                    .height(Length::Auto)
                    .child(
                        Button::new(spec.controls.add_label.clone())
                            .variant(button_variant)
                            .on_click(ctx.link().callback(|_| Msg::AddTask))
                            .automation_id("add-btn")
                            .key("add-btn"),
                    )
                    .child(
                        Button::new(spec.controls.toggle_label.clone())
                            .variant(button_variant)
                            .on_click(ctx.link().callback(|_| Msg::ToggleSelectedDone))
                            .automation_id("toggle-btn")
                            .key("toggle-btn"),
                    )
                    .child(
                        Button::new(spec.controls.clear_label.clone())
                            .variant(button_variant)
                            .on_click(ctx.link().callback(|_| Msg::ClearDraft))
                            .automation_id("clear-btn")
                            .key("clear-btn"),
                    );
                stack = stack.child(actions);
            }
            ControlSlot::Filter => {
                let checkbox = Checkbox::new(ctx.state.only_open)
                    .label(spec.controls.filter_label.clone())
                    .on_toggle(ctx.link().callback(|ev: CheckboxEvent| {
                        Msg::ToggleOnlyOpen(ev.state == CheckboxState::Checked)
                    }))
                    .automation_id("only-open")
                    .key("only-open");
                stack = stack.child(checkbox);
            }
            ControlSlot::Progress => {
                if spec.layout.show_progress {
                    let progress = ProgressBar::new(ctx.state.completed_ratio())
                        .label("Done")
                        .show_percentage(true)
                        .key("progress-bar");
                    stack = stack.child(progress);
                }
            }
        }
    }

    let selected_label = ctx
        .state
        .selected_task
        .as_ref()
        .map(|id| format!("#{id}"))
        .unwrap_or_else(|| "none".to_string());
    let anchor_label = ctx
        .state
        .draft
        .anchor()
        .map(|a| a.to_string())
        .unwrap_or_else(|| "-".to_string());

    let state_summary = Text::new(format!(
        "State: sel={selected_label} cur={} anc={anchor_label} acts={} open={}",
        ctx.state.draft.cursor(),
        ctx.state.interaction_count,
        ctx.state.only_open
    ))
    .style(theme.muted)
    .automation_id("state-summary")
    .key("state-summary");

    stack = stack.child(state_summary);

    let mut frame = Frame::new()
        .title(spec.chrome.editor_title.clone())
        .border(border_enabled)
        .border_style(border_style)
        .padding(horizontal_padding())
        .child(stack);

    if detail_focused {
        frame = frame.style(theme.focus);
    }

    frame
}

fn build_workspace(spec: &ViewSpec, list_pane: Frame, detail_pane: Frame) -> Element {
    let list_weight = spec.layout.list_weight;
    let detail_weight = spec.layout.detail_weight;

    match spec.layout.orientation {
        Orientation::Horizontal => {
            let list = list_pane.width(Length::Flex(list_weight)).key("list-pane");
            let detail = detail_pane
                .width(Length::Flex(detail_weight))
                .key("controls-pane");
            let mut row = HStack::new().gap(spec.layout.gap).height(Length::Flex(1));
            if spec.layout.swap_panels {
                row = row.child(detail).child(list);
            } else {
                row = row.child(list).child(detail);
            }
            row.into()
        }
        Orientation::Vertical => {
            let list = list_pane.height(Length::Flex(list_weight)).key("list-pane");
            let detail = detail_pane
                .height(Length::Flex(detail_weight))
                .key("controls-pane");
            let mut col = VStack::new().gap(spec.layout.gap).height(Length::Flex(1));
            if spec.layout.swap_panels {
                col = col.child(detail).child(list);
            } else {
                col = col.child(list).child(detail);
            }
            col.into()
        }
    }
}

fn build_metrics_bar(
    state: &LabState,
    theme: &Theme,
    border_enabled: bool,
    border_style: BorderStyle,
) -> Element {
    let timing_text = match state.view.timing() {
        Some(timing) => format!(
            "io={}us parse={}us apply={}us ({}B)",
            timing.read.as_micros(),
            timing.parse.as_micros(),
            state.apply_duration.as_micros(),
            timing.bytes
        ),
        None => "no valid reload yet".to_string(),
    };

    let line = format!(
        "watch={} rev={} rej={} {timing_text}",
        watcher_backend_name(),
        state.spec_revision,
        state.rejected_edits,
    );

    let file_hint = state
        .view
        .path()
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("spec.json")
        .to_string();

    Frame::new()
        .title(state.view.value().chrome.metrics_title.clone())
        .footer_right(file_hint)
        .border(border_enabled)
        .border_style(border_style)
        .height(Length::Auto)
        .padding(horizontal_padding())
        .child(
            Text::new(line)
                .style(theme.muted)
                .automation_id("metrics-line")
                .key("metrics-line"),
        )
        .into()
}

fn build_footer(theme: &Theme) -> Element {
    Text::new("Tab: focus  Up/Down: select  Enter: add  Ctrl+R: reload  Esc/Ctrl+Q: quit")
        .style(theme.muted)
        .height(Length::Auto)
        .into()
}
