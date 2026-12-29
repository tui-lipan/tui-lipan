//! Keyed async resource management with bounded caching, refresh, retry, invalidation,
//! cooperative cancellation, and stale-result protection.
//!
//! cargo run --example async_resource
//!
//! Use Up/Down to switch services (cache holds 3 of 6), `r` to refresh, `t` to retry a failed
//! load, `i` to invalidate the active service, `I` to invalidate all, `c` to cancel an in-flight
//! load, and `q` to quit.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use tui_lipan::prelude::*;
use tui_lipan::{CancellationToken, Resource, ResourceEvent, ResourceState};

const SERVICES: [(&str, &str); 6] = [
    ("auth", "Auth API"),
    ("billing", "Billing Ledger (flaky)"),
    ("search", "Search Index (slow)"),
    ("metrics", "Metrics Ingest"),
    ("webhooks", "Webhook Dispatcher"),
    ("storage", "Object Storage"),
];

const CACHE_CAPACITY: usize = 3;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServiceReport {
    pub service: String,
    pub revision: usize,
    pub latency_ms: u64,
    pub summary: String,
}

#[derive(Clone)]
pub struct SimulatedBackend {
    pub base_delay: Duration,
    attempts: Arc<AtomicUsize>,
    billing_should_fail: Arc<AtomicBool>,
}

impl SimulatedBackend {
    pub fn new(base_delay: Duration) -> Self {
        Self {
            base_delay,
            attempts: Arc::new(AtomicUsize::new(0)),
            billing_should_fail: Arc::new(AtomicBool::new(true)),
        }
    }

    pub fn attempts(&self) -> usize {
        self.attempts.load(Ordering::Acquire)
    }

    fn fetch(
        &self,
        key: &str,
        cancel: &CancellationToken,
    ) -> std::result::Result<ServiceReport, String> {
        let revision = self.attempts.fetch_add(1, Ordering::AcqRel) + 1;
        let steps = if key == "search" { 8 } else { 2 };
        let step_delay = self.base_delay / 2;
        for _ in 0..steps {
            if cancel.is_cancelled() {
                return Err("cancelled".to_owned());
            }
            if !step_delay.is_zero() {
                std::thread::sleep(step_delay);
            }
        }
        if cancel.is_cancelled() {
            return Err("cancelled".to_owned());
        }

        if key == "billing" && self.billing_should_fail.swap(false, Ordering::AcqRel) {
            return Err("503 upstream ledger timeout (press t to retry)".to_owned());
        }

        let latency_ms = match key {
            "auth" => 12,
            "billing" => 48,
            "search" => 185,
            "metrics" => 21,
            "webhooks" => 34,
            _ => 19,
        };
        let label = SERVICES
            .iter()
            .find(|(id, _)| *id == key)
            .map_or(key, |(_, name)| *name);

        Ok(ServiceReport {
            service: label.to_owned(),
            revision,
            latency_ms,
            summary: format!("Healthy snapshot #{revision} for `{key}`."),
        })
    }
}

pub struct ServiceInspector {
    pub backend: SimulatedBackend,
}

impl Default for ServiceInspector {
    fn default() -> Self {
        Self {
            backend: SimulatedBackend::new(Duration::from_millis(90)),
        }
    }
}

pub struct State {
    pub selected: usize,
    pub report: Resource<String, ServiceReport, String>,
    pub notice: String,
}

#[derive(Clone, Debug)]
pub enum Msg {
    Select(usize),
    Refresh,
    Retry,
    InvalidateCurrent,
    InvalidateAll,
    Cancel,
    ReportLoaded(ResourceEvent<String, ServiceReport, String>),
}

impl ServiceInspector {
    fn selected_key(index: usize) -> String {
        SERVICES[index].0.to_owned()
    }

    fn load_selected(&self, state: &mut State, link: &Link<Msg>) -> Option<Command> {
        let key = Self::selected_key(state.selected);
        let backend = self.backend.clone();
        state
            .report
            .load(key, link, Msg::ReportLoaded, move |id, cancel| {
                backend.fetch(id, cancel)
            })
    }
}

impl Component for ServiceInspector {
    type Properties = ();
    type State = State;
    type Message = Msg;

    fn create_state(&self, _props: &()) -> State {
        State {
            selected: 0,
            report: Resource::new()
                .cache_capacity(CACHE_CAPACITY)
                .task_key("service-report"),
            notice: "Select a service to inspect.".to_owned(),
        }
    }

    fn init(&mut self, ctx: &mut Context<Self>) -> Update {
        let link = ctx.link().clone();
        let cmd = self.load_selected(&mut ctx.state, &link);
        Update::render_with_command(cmd)
    }

    fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
        let link = ctx.link().clone();
        match msg {
            Msg::Select(index) => {
                if index >= SERVICES.len() {
                    return Update::none();
                }
                ctx.state.selected = index;
                let key = Self::selected_key(index);
                let was_cached = ctx.state.report.contains_cached(&key);
                let cmd = self.load_selected(&mut ctx.state, &link);
                ctx.state.notice = if cmd.is_none() && was_cached {
                    format!("Served `{key}` immediately from bounded cache.")
                } else if cmd.is_some() {
                    format!("Loading `{key}`...")
                } else {
                    format!("Viewing `{key}`.")
                };
                Update::render_with_command(cmd)
            }
            Msg::Refresh => {
                let backend = self.backend.clone();
                let cmd = ctx
                    .state
                    .report
                    .refresh(&link, Msg::ReportLoaded, move |id, cancel| {
                        backend.fetch(id, cancel)
                    });
                if cmd.is_some() {
                    ctx.state.notice = "Refreshing active service...".to_owned();
                }
                Update::render_with_command(cmd)
            }
            Msg::Retry => {
                let backend = self.backend.clone();
                let cmd = ctx
                    .state
                    .report
                    .retry(&link, Msg::ReportLoaded, move |id, cancel| {
                        backend.fetch(id, cancel)
                    });
                if cmd.is_some() {
                    ctx.state.notice = "Retrying failed service...".to_owned();
                } else {
                    ctx.state.notice = "Nothing failed to retry.".to_owned();
                }
                Update::render_with_command(cmd)
            }
            Msg::InvalidateCurrent => {
                let key = Self::selected_key(ctx.state.selected);
                let changed = ctx.state.report.invalidate(&key);
                ctx.state.notice = if changed {
                    format!("Invalidated `{key}`; press Enter or r to reload.")
                } else {
                    format!("`{key}` was already stale or uncached.")
                };
                Update::render()
            }
            Msg::InvalidateAll => {
                let changed = ctx.state.report.invalidate_all();
                ctx.state.notice = if changed {
                    "Cleared cache and marked active service stale.".to_owned()
                } else {
                    "Cache is already empty.".to_owned()
                };
                Update::render()
            }
            Msg::Cancel => {
                if ctx.state.report.cancel() {
                    ctx.state.notice = "Cancelled in-flight load.".to_owned();
                } else {
                    ctx.state.notice = "No active load to cancel.".to_owned();
                }
                Update::render()
            }
            Msg::ReportLoaded(event) => {
                let key = event.key().clone();
                if ctx.state.report.apply(event) {
                    ctx.state.notice = match ctx.state.report.state() {
                        ResourceState::Ready(report) => {
                            format!("Loaded `{key}` (rev #{}).", report.revision)
                        }
                        ResourceState::Error { error, .. } => {
                            format!("Failed `{key}`: {error}")
                        }
                        _ => format!("Updated `{key}`."),
                    };
                    Update::render()
                } else {
                    Update::none()
                }
            }
        }
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        if !key.mods.is_empty() && key.mods != KeyMods::SHIFT {
            return KeyUpdate::unhandled(Update::none());
        }
        match key.code {
            KeyCode::Char('q') => {
                ctx.quit();
                KeyUpdate::handled(Update::none())
            }
            KeyCode::Char('r') => {
                ctx.link().send(Msg::Refresh);
                KeyUpdate::handled(Update::none())
            }
            KeyCode::Char('t') => {
                ctx.link().send(Msg::Retry);
                KeyUpdate::handled(Update::none())
            }
            KeyCode::Char('i') => {
                ctx.link().send(Msg::InvalidateCurrent);
                KeyUpdate::handled(Update::none())
            }
            KeyCode::Char('I') => {
                ctx.link().send(Msg::InvalidateAll);
                KeyUpdate::handled(Update::none())
            }
            KeyCode::Char('c') => {
                ctx.link().send(Msg::Cancel);
                KeyUpdate::handled(Update::none())
            }
            _ => KeyUpdate::unhandled(Update::none()),
        }
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let link = ctx.link();
        let resource = &ctx.state.report;

        let items = SERVICES.iter().map(|(id, name)| {
            let key = (*id).to_owned();
            let suffix = if resource.contains_cached(&key) {
                " [cached]"
            } else if resource.key().is_some_and(|active| active == id) && resource.is_stale() {
                " [stale]"
            } else {
                ""
            };
            ListItem::new(format!("{name}{suffix}"))
        });

        let sidebar = Frame::new().title("Services").width(Length::Px(34)).child(
            List::new()
                .items(items)
                .selected(ctx.state.selected)
                .on_select(link.callback(|event: ListEvent| Msg::Select(event.index)))
                .on_activate(link.callback(|event: ListEvent| Msg::Select(event.index)))
                .key("services"),
        );

        let controls = HStack::new()
            .gap(1)
            .height(Length::Auto)
            .child(
                Button::new("Refresh")
                    .shortcut("r")
                    .on_click(link.callback(|_| Msg::Refresh))
                    .key("btn-refresh"),
            )
            .child(
                Button::new("Retry")
                    .shortcut("t")
                    .disabled(!resource.is_error())
                    .on_click(link.callback(|_| Msg::Retry))
                    .key("btn-retry"),
            )
            .child(
                Button::new("Invalidate")
                    .shortcut("i")
                    .on_click(link.callback(|_| Msg::InvalidateCurrent))
                    .key("btn-invalidate"),
            )
            .child(
                Button::new("Cancel")
                    .shortcut("c")
                    .disabled(!resource.is_loading())
                    .on_click(link.callback(|_| Msg::Cancel))
                    .key("btn-cancel"),
            );

        let detail_body: Element = match resource.state() {
            ResourceState::Idle => {
                Text::new("No active snapshot. Select a service or press Refresh.").into()
            }
            ResourceState::Loading => Spinner::new().label("Loading service report...").into(),
            ResourceState::Ready(report) => render_report(report, resource.is_stale(), false),
            ResourceState::Refreshing(report) => render_report(report, resource.is_stale(), true),
            ResourceState::Error { error, stale } => {
                let mut stack = VStack::new()
                    .gap(1)
                    .child(Text::new(format!("Error: {error}")).style(Style::new().fg(Color::Red)));
                if let Some(report) = stale {
                    stack = stack
                        .child(Text::new("Showing last good snapshot:"))
                        .child(render_report(report, true, false));
                }
                stack.into()
            }
        };

        let inspector = Frame::new().title("Inspector").padding(1).child(
            VStack::new()
                .gap(1)
                .child(controls)
                .child(detail_body)
                .child(Text::new(ctx.state.notice.as_str())),
        );

        let state_label = match resource.state() {
            ResourceState::Idle => "Idle",
            ResourceState::Loading => "Loading",
            ResourceState::Ready(_) if resource.is_stale() => "Ready (stale)",
            ResourceState::Ready(_) => "Ready",
            ResourceState::Refreshing(_) => "Refreshing",
            ResourceState::Error { .. } => "Error",
        };
        let active_key = resource.key().map_or("-", String::as_str);
        let status = StatusBar::new()
            .left(Text::new(format!("{active_key}: {state_label}")))
            .center(Text::new(format!(
                "Cache {}/{} | Fetches {}",
                resource.cached_len(),
                resource.capacity(),
                self.backend.attempts(),
            )))
            .right(Text::new(
                "r:refresh t:retry i:invalidate I:clear-cache c:cancel q:quit",
            ));

        VStack::new()
            .child(HStack::new().child(sidebar).child(inspector))
            .child(status)
            .into()
    }
}

fn render_report(report: &ServiceReport, stale: bool, refreshing: bool) -> Element {
    let mut stack = VStack::new().gap(1);
    if refreshing {
        stack = stack.child(Spinner::new().label("Refreshing snapshot..."));
    } else if stale {
        stack = stack.child(
            Text::new("Snapshot marked stale (press Enter or r to reload)")
                .style(Style::new().fg(Color::Yellow)),
        );
    }
    stack
        .child(Text::new(format!("Service: {}", report.service)))
        .child(Text::new(format!("Revision: #{}", report.revision)))
        .child(Text::new(format!("Latency: {} ms", report.latency_ms)))
        .child(Text::new(report.summary.as_str()))
        .into()
}

#[allow(dead_code)]
fn main() -> Result<()> {
    App::new()
        .title("Async Resource")
        .mount(ServiceInspector::default())
        .run()
}
