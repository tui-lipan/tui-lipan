use std::path::PathBuf;
use std::time::{Duration, Instant};

use tui_lipan::ChoiceEvent;
use tui_lipan::prelude::*;

use super::spec::{ControlSlot, Orientation, SpecError, ViewSpec};
use super::watcher::{
    ReloadFailure, ReloadPayload, WatchConfig, WatchUpdate, WatcherStopHandle, load_spec_file,
    spawn_spec_watcher, watcher_backend_name,
};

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

#[derive(Clone, Debug)]
pub struct ReloadTiming {
    pub io_duration: Duration,
    pub parse_duration: Duration,
    pub apply_duration: Duration,
    pub byte_len: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReloadErrorBanner {
    pub message: String,
    pub transient_retries: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LabProps {
    pub spec_path: PathBuf,
    pub watch_config: WatchConfig,
    pub watch_enabled: bool,
}

impl Default for LabProps {
    fn default() -> Self {
        Self {
            spec_path: PathBuf::from("examples/assets/in_process_hot_reload.json"),
            watch_config: WatchConfig::default(),
            watch_enabled: true,
        }
    }
}

pub struct LabState {
    pub pid: u32,
    pub spec_path: PathBuf,
    pub watch_config: WatchConfig,
    pub watch_enabled: bool,
    pub watcher_ready: bool,
    pub spec: ViewSpec,
    pub spec_revision: u64,
    pub rejected_edits: u64,
    pub last_error: Option<ReloadErrorBanner>,
    pub last_timing: Option<ReloadTiming>,
    pub tasks: Vec<TaskItem>,
    pub next_task_id: u64,
    pub selected_task: Option<ItemId>,
    pub draft: TextInput,
    pub only_open: bool,
    pub interaction_count: u64,
    watcher_stop: Option<WatcherStopHandle>,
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
            spec_path: props.spec_path.clone(),
            watch_config: props.watch_config,
            watch_enabled: props.watch_enabled,
            watcher_ready: false,
            spec: ViewSpec::default(),
            spec_revision: 0,
            rejected_edits: 0,
            last_error: None,
            last_timing: None,
            tasks,
            next_task_id: 106,
            selected_task: Some(ItemId::from(102u64)),
            draft: TextInput::new("typed rust draft"),
            only_open: false,
            interaction_count: 0,
            watcher_stop: None,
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
    Watch(WatchUpdate),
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
        let path = ctx.state.spec_path.clone();
        let initial_hash = match load_spec_file(&path) {
            Ok((spec, hash, io_duration, parse_duration, byte_len)) => {
                ctx.state.spec = spec;
                ctx.state.spec_revision = 1;
                ctx.state.last_error = None;
                ctx.state.last_timing = Some(ReloadTiming {
                    io_duration,
                    parse_duration,
                    apply_duration: Duration::ZERO,
                    byte_len,
                });
                Some(hash)
            }
            Err(err) => {
                ctx.state.rejected_edits = ctx.state.rejected_edits.saturating_add(1);
                ctx.state.last_error = Some(ReloadErrorBanner {
                    message: err.to_string(),
                    transient_retries: 0,
                });
                None
            }
        };

        if !ctx.state.watch_enabled {
            return Update::full();
        }

        let (handle, stop_flag) = WatcherStopHandle::new();
        ctx.state.watcher_stop = Some(handle);
        let config = ctx.state.watch_config;

        let cmd = ctx.link().command(move |link| {
            if let Err(err) = spawn_spec_watcher(
                path,
                initial_hash,
                config,
                stop_flag,
                link.clone(),
                Msg::Watch,
            ) {
                link.send_if_not_cancelled(Msg::Watch(WatchUpdate::Rejected(ReloadFailure {
                    error: SpecError::io(format!("failed to start watcher thread: {err}")),
                    transient_retries: 0,
                })));
            }
        });

        Update::full_with_command(cmd)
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
            Msg::ManualReload => match load_spec_file(&ctx.state.spec_path) {
                Ok((spec, _hash, io_duration, parse_duration, byte_len)) => {
                    apply_reload_payload(
                        &mut ctx.state,
                        ReloadPayload {
                            spec,
                            io_duration,
                            parse_duration,
                            byte_len,
                        },
                    );
                    Update::full()
                }
                Err(error) => {
                    apply_reload_failure(
                        &mut ctx.state,
                        ReloadFailure {
                            error,
                            transient_retries: 0,
                        },
                    );
                    Update::render()
                }
            },
            Msg::Watch(WatchUpdate::Ready) => {
                ctx.state.watcher_ready = true;
                Update::none()
            }
            Msg::Watch(WatchUpdate::Applied(payload)) => {
                apply_reload_payload(&mut ctx.state, *payload);
                Update::full()
            }
            Msg::Watch(WatchUpdate::Rejected(failure)) => {
                let msg = failure.error.to_string();
                apply_reload_failure(&mut ctx.state, failure);
                ctx.toast()
                    .push(Toast::new(msg).title(Some("Hot Reload Rejected")));
                Update::render()
            }
            Msg::Quit => {
                ctx.quit();
                Update::none()
            }
        }
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let spec = &ctx.state.spec;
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

fn apply_reload_payload(state: &mut LabState, payload: ReloadPayload) {
    let apply_start = Instant::now();
    state.spec = payload.spec;
    state.spec_revision = state.spec_revision.saturating_add(1);
    state.last_error = None;
    state.last_timing = Some(ReloadTiming {
        io_duration: payload.io_duration,
        parse_duration: payload.parse_duration,
        apply_duration: apply_start.elapsed(),
        byte_len: payload.byte_len,
    });
}

fn apply_reload_failure(state: &mut LabState, failure: ReloadFailure) {
    state.rejected_edits = state.rejected_edits.saturating_add(1);
    state.last_error = Some(ReloadErrorBanner {
        message: failure.error.to_string(),
        transient_retries: failure.transient_retries,
    });
}

fn build_header(state: &LabState, theme: &Theme) -> Element {
    let spec = &state.spec;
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

    let status_text = if state.last_error.is_some() {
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
    let banner = state.last_error.as_ref()?;
    let retry_note = if banner.transient_retries > 0 {
        format!(" (after {} transient retries)", banner.transient_retries)
    } else {
        String::new()
    };
    let text = format!(
        "Keeping rev {} active — rejected edit{retry_note}: {}",
        state.spec_revision, banner.message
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
    let spec = &ctx.state.spec;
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
    let spec = &ctx.state.spec;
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
    let timing_text = match &state.last_timing {
        Some(t) => format!(
            "io={}us parse={}us apply={}us ({}B)",
            t.io_duration.as_micros(),
            t.parse_duration.as_micros(),
            t.apply_duration.as_micros(),
            t.byte_len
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
        .spec_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("spec.json")
        .to_string();

    Frame::new()
        .title(state.spec.chrome.metrics_title.clone())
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
