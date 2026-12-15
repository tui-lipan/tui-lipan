use rustc_hash::FxHashMap;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use crate::app::context::SurfaceMode;
use crate::app::input::command_registry::CommandRegistry;
use crate::callback::{CancellationToken, CommandLink, Dispatcher, Link, ScopeId};
use crate::clipboard::ClipboardConfig;
use crate::core::component::{
    Command, CommandRuntime, Component, Context, FocusContext, HoverContext, RuntimeId,
    ScrollContext, TaskPolicy, Update,
};
use crate::core::element::{Element, ElementKind};
use crate::core::nested::{ComponentRegistry, ComponentRegistryConfig, HostState};
use crate::core::runtime_env::{
    RuntimeEnv, ScrollDependency, ScrollDependencyKind, ScrollIdentity,
};
use crate::overlay::OverlayManager;
use crate::style::{Rect, Theme};
use crate::widgets::{Frame, Splitter, Text, VStack};

use crate::test_backend::TestBackend;

fn new_registry(runtime_id: RuntimeId) -> ComponentRegistry {
    let dispatcher = Dispatcher::new(|_, _| {});
    let (command_tx, _command_rx, _wake) = super::CommandTx::channel();
    let quit = Rc::new(Cell::new(false));
    let overlay_manager = Rc::new(RefCell::new(OverlayManager::new()));

    ComponentRegistry::new(ComponentRegistryConfig {
        dispatcher,
        command_tx,
        env: RuntimeEnv {
            runtime_id,
            command_registry: CommandRegistry::default(),
            quit,
            focus: Rc::new(FocusContext::default()),
            hover: Rc::new(HoverContext::default()),
            scroll: Rc::new(ScrollContext::default()),
            animations: Rc::new(crate::animation::AnimationRegistry::default()),
            overlay_manager,
            focus_request: Rc::new(RefCell::new(None)),
            mouse_capture: Rc::new(Cell::new(true)),
            pointer_mode: Rc::default(),
            modifier_key_reporting: Rc::new(Cell::new(false)),
            modifier_key_reporting_keeps_shift: Rc::new(Cell::new(true)),
            surface_mode: SurfaceMode::Fullscreen,
            transcript_history: Rc::new(RefCell::new(Vec::new())),
            pending_transcript_entries: Rc::new(RefCell::new(VecDeque::new())),
            clipboard: crate::clipboard::test_clipboard(),
            clipboard_config: Rc::new(RefCell::new(ClipboardConfig::default())),
            clipboard_config_changed: Rc::new(Cell::new(false)),
            framework_keymap_request: Rc::default(),
            theme_request: Rc::default(),
            active_theme: Rc::new(RefCell::new(Theme::default())),
            active_theme_generation: Rc::new(Cell::new(1)),
            has_provider_theme: Rc::new(Cell::new(false)),
            effect_phase: Rc::new(Cell::new(0)),
            contexts: Rc::new(RefCell::new(FxHashMap::default())),
            context_generations: Rc::new(RefCell::new(FxHashMap::default())),
            host_terminal_colors: Rc::new(Cell::new(None)),
            host_color_scheme: Rc::new(Cell::new(None)),
            host_terminal_color_generation: Rc::new(Cell::new(0)),
            host_terminal_color_refresh_requested: Rc::new(Cell::new(false)),
            host_cursor_style: Rc::new(Cell::new(None)),
            host_terminal_color_refresh_enabled: false,
            mouse_capture_generation: Rc::new(Cell::new(1)),
            memo_dependency_recorder: Rc::new(RefCell::new(None)),
            full_repaint: Rc::new(Cell::new(false)),
            title_request: Default::default(),
            announcement: Rc::default(),
            announcement_changed: Rc::default(),
            host_default_background: Default::default(),
            host: Default::default(),
            host_cell: Default::default(),
            host_surface_limit: Default::default(),
            host_drag_and_drop: Default::default(),
            program_resume_host: Default::default(),
            devtools_request: Rc::new(RefCell::new(None)),
            #[cfg(feature = "devtools")]
            devtools_metrics: Rc::new(crate::core::runtime_env::DevToolsMetrics::default()),
            pending_ui_snapshot: Rc::default(),
            paint_observers: Rc::default(),
            #[cfg(feature = "terminal-core")]
            terminal_presentation_observers: Rc::default(),
            copy_feedback_request: Rc::new(RefCell::new(Vec::new())),
            command_chord_pending_since: Rc::new(Cell::new(None)),
            command_chord_prefix: Rc::default(),
            command_chord_reveal_delay: Rc::new(Cell::new(std::time::Duration::ZERO)),
            command_chord_cancel: Rc::new(Cell::new(false)),
            tooltip_closed_at: Rc::default(),
            tooltip_fading: Rc::default(),
            tooltip_opened_at: Rc::default(),
            cursor_trail: Rc::new(Cell::new(None)),
            cursor_trail_skip: Rc::new(Cell::new(false)),
            scroll_multiplier: Rc::new(Cell::new(crate::app::ScrollMultiplier::default())),
            clock: crate::core::runtime_env::SessionClock::new(
                crate::automation::ClockMode::Controlled,
            ),
            activity: std::sync::Arc::new(crate::core::runtime_env::RuntimeActivity::default()),
            last_mouse: Rc::new(Cell::new(None)),
        },
    })
}

fn find_first_component_scope(element: &Element) -> Option<ScopeId> {
    match &element.kind {
        ElementKind::Group(group) => Some(group.scope),
        _ => {
            for child in element.kind.children() {
                if let Some(scope) = find_first_component_scope(child) {
                    return Some(scope);
                }
            }
            None
        }
    }
}

struct Counter;

enum CounterMsg {
    Inc,
}

#[cfg(feature = "devtools")]
struct DevToolsMetricsProbe;

#[cfg(feature = "devtools")]
enum DevToolsMetricsMsg {
    Replace,
    Clear,
}

#[cfg(feature = "devtools")]
impl Component for DevToolsMetricsProbe {
    type Message = DevToolsMetricsMsg;
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
        match msg {
            DevToolsMetricsMsg::Replace => {
                ctx.set_devtools_metrics(|| [crate::DevToolsMetric::new("Queue", "3")]);
            }
            DevToolsMetricsMsg::Clear => {
                ctx.set_devtools_metrics(std::iter::empty);
            }
        }
        Update::none()
    }

    fn init(&mut self, ctx: &mut Context<Self>) -> Update {
        ctx.set_devtools_metrics(|| {
            [
                crate::DevToolsMetric::new("Panes", "4"),
                crate::DevToolsMetric::new("Clients", "2"),
            ]
        });
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        Text::new("metrics").into()
    }
}

#[cfg(not(feature = "devtools"))]
struct DisabledDevToolsMetricsProbe;

#[cfg(not(feature = "devtools"))]
impl Component for DisabledDevToolsMetricsProbe {
    type Message = ();
    type Properties = Rc<Cell<bool>>;
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn init(&mut self, ctx: &mut Context<Self>) -> Update {
        let invoked = Rc::clone(&ctx.props);
        ctx.set_devtools_metrics(move || {
            invoked.set(true);
            [crate::DevToolsMetric::new(
                "Built",
                format!("{}", expensive_metric()),
            )]
        });
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        Text::new("metrics disabled").into()
    }
}

#[cfg(not(feature = "devtools"))]
fn expensive_metric() -> usize {
    42
}

struct SnapshotCallbackProbe;

enum SnapshotCallbackMsg {
    Request(u8),
    Captured(u8, crate::ui_snapshot::UiSnapshot),
}

impl Component for SnapshotCallbackProbe {
    type Message = SnapshotCallbackMsg;
    type Properties = ();
    /// Each delivered snapshot's tag and first captured row.
    type State = Vec<(u8, String)>;

    fn create_state(&self, _props: &Self::Properties) -> Self::State {
        Vec::new()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        Text::new("snapshot callback probe").into()
    }

    fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
        match msg {
            SnapshotCallbackMsg::Request(tag) => {
                let callback = ctx
                    .link()
                    .callback(move |snapshot| SnapshotCallbackMsg::Captured(tag, snapshot));
                ctx.request_ui_snapshot(callback);
            }
            SnapshotCallbackMsg::Captured(tag, snapshot) => {
                let row = snapshot.frame.to_fixed_grid_lines().remove(0);
                ctx.state.push((tag, row.trim_end().to_string()));
            }
        }
        Update::none()
    }
}

#[test]
fn request_ui_snapshot_serves_every_caller_from_the_next_paint() {
    let mut backend = TestBackend::new(SnapshotCallbackProbe);
    backend.render();

    // Neither update asks for a repaint; the pending snapshot has to force one on its own.
    backend.enqueue(SnapshotCallbackMsg::Request(1));
    backend.enqueue(SnapshotCallbackMsg::Request(2));
    backend.pump().expect("pump should succeed");

    assert_eq!(
        backend.state(),
        &vec![
            (1, "snapshot callback probe".to_string()),
            (2, "snapshot callback probe".to_string()),
        ],
        "both callbacks should get the same paint, and their messages should be handled by the same pump",
    );
    assert!(
        backend
            .runner
            .core
            .ctx
            .take_pending_ui_snapshot()
            .is_empty()
    );
}

#[test]
fn request_ui_snapshot_shares_a_paint_with_a_slot_request() {
    struct SlotAndCallback;

    impl Component for SlotAndCallback {
        type Message = ();
        type Properties = ();
        type State = (crate::ui_snapshot::UiSnapshotSlot, Rc<Cell<usize>>);

        fn create_state(&self, _props: &Self::Properties) -> Self::State {
            Default::default()
        }

        fn view(&self, _ctx: &Context<Self>) -> Element {
            Text::new("shared").into()
        }

        fn update(&mut self, _msg: (), ctx: &mut Context<Self>) -> Update {
            let slot = ctx.state.0.clone();
            ctx.request_ui_snapshot_to_slot(&slot);
            let delivered = Rc::clone(&ctx.state.1);
            ctx.request_ui_snapshot(crate::callback::Callback::new(move |_| {
                delivered.set(delivered.get() + 1);
            }));
            Update::none()
        }
    }

    let mut backend = TestBackend::new(SlotAndCallback);
    backend.dispatch(()).expect("dispatch should succeed");

    assert!(backend.state().0.take().is_some());
    assert_eq!(backend.state().1.get(), 1);
}

#[test]
fn a_slot_snapshot_leaves_messages_the_render_queued_for_the_next_pump() {
    // Only a callback's message is the answer a pump waits for, as in the runner. A render that
    // queues something of its own while serving a slot must not have it handled early.
    struct QueuesOnRender;

    impl Component for QueuesOnRender {
        type Message = bool;
        type Properties = ();
        type State = (crate::ui_snapshot::UiSnapshotSlot, usize);

        fn create_state(&self, _props: &Self::Properties) -> Self::State {
            Default::default()
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            ctx.link().send(false);
            Text::new("queues on render").into()
        }

        fn update(&mut self, request: bool, ctx: &mut Context<Self>) -> Update {
            if request {
                let slot = ctx.state.0.clone();
                ctx.request_ui_snapshot_to_slot(&slot);
            } else {
                ctx.state.1 += 1;
            }
            Update::none()
        }
    }

    let mut backend = TestBackend::new(QueuesOnRender);
    backend.render();
    backend.pump().expect("pump should succeed");
    let handled = backend.state().1;

    backend.dispatch(true).expect("dispatch should succeed");

    assert!(backend.state().0.take().is_some());
    assert_eq!(
        backend.state().1,
        handled,
        "the snapshot's render queued a message that should wait for the next pump",
    );
    backend.pump().expect("pump should succeed");
    assert_eq!(backend.state().1, handled + 1);
}

#[test]
fn a_chain_of_snapshot_callbacks_runs_on_a_constant_stack() {
    // Each captured frame asks for the next one, as a recording loop would. The runner serves that
    // one iteration at a time; `pump` must not grow the stack per capture either.
    struct Chain;

    enum ChainMsg {
        Start,
        Captured,
    }

    const LINKS: usize = 2_000;

    impl Component for Chain {
        type Message = ChainMsg;
        type Properties = ();
        type State = usize;

        fn create_state(&self, _props: &Self::Properties) -> Self::State {
            0
        }

        fn view(&self, _ctx: &Context<Self>) -> Element {
            Text::new("chain").into()
        }

        fn update(&mut self, msg: ChainMsg, ctx: &mut Context<Self>) -> Update {
            if let ChainMsg::Captured = msg {
                ctx.state += 1;
            }
            if ctx.state < LINKS {
                ctx.request_ui_snapshot(ctx.link().callback(|_| ChainMsg::Captured));
            }
            Update::none()
        }
    }

    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            let mut backend = TestBackend::new(Chain);
            backend
                .dispatch(ChainMsg::Start)
                .expect("dispatch should succeed");
            assert_eq!(*backend.state(), LINKS, "one pump serves the whole chain");
        })
        .expect("spawn the small-stack thread")
        .join()
        .expect("the chain should not overflow the stack");
}

struct PaintObserverProbe;

enum PaintObserverMsg {
    Subscribe,
    Unsubscribe,
    Bump,
    Painted(crate::capture::PaintedFrame),
}

#[derive(Default)]
struct PaintObserverState {
    subscription: Option<crate::capture::PaintSubscription>,
    count: u32,
    /// Each delivered frame's sequence number and first row.
    frames: Vec<(u64, String)>,
}

impl Component for PaintObserverProbe {
    type Message = PaintObserverMsg;
    type Properties = ();
    type State = PaintObserverState;

    fn create_state(&self, _props: &Self::Properties) -> Self::State {
        PaintObserverState::default()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        Text::new(format!("count {}", ctx.state.count)).into()
    }

    fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
        match msg {
            PaintObserverMsg::Subscribe => {
                let callback = ctx.link().callback(PaintObserverMsg::Painted);
                ctx.state.subscription = Some(ctx.observe_painted_frames(callback));
                Update::none()
            }
            PaintObserverMsg::Unsubscribe => {
                ctx.state.subscription = None;
                Update::none()
            }
            PaintObserverMsg::Bump => {
                ctx.state.count += 1;
                Update::full()
            }
            PaintObserverMsg::Painted(painted) => {
                let row = painted.frame.to_fixed_grid_lines().remove(0);
                ctx.state
                    .frames
                    .push((painted.sequence, row.trim_end().to_string()));
                Update::none()
            }
        }
    }
}

#[test]
fn observe_painted_frames_is_passive_and_sees_every_paint() {
    let mut backend = TestBackend::new(PaintObserverProbe);
    backend.render();

    backend
        .dispatch(PaintObserverMsg::Subscribe)
        .expect("dispatch should succeed");
    assert!(
        backend.state().frames.is_empty(),
        "subscribing must not paint on its own",
    );
    assert!(
        !backend.runner.core.ctx.take_full_repaint_request(),
        "subscribing must not ask the runner for a repaint",
    );

    backend
        .dispatch(PaintObserverMsg::Bump)
        .expect("dispatch should succeed");
    backend
        .dispatch(PaintObserverMsg::Bump)
        .expect("dispatch should succeed");
    assert_eq!(
        backend.state().frames,
        vec![(1, "count 1".to_string()), (2, "count 2".to_string())],
        "each paint should reach the observer, handled by the pump that painted it",
    );

    backend.pump().expect("pump should succeed");
    assert_eq!(
        backend.state().frames.len(),
        2,
        "handling a frame without a view change must not paint again",
    );

    backend
        .dispatch(PaintObserverMsg::Unsubscribe)
        .expect("dispatch should succeed");
    backend
        .dispatch(PaintObserverMsg::Bump)
        .expect("dispatch should succeed");
    assert_eq!(
        backend.state().frames.len(),
        2,
        "no frames after unsubscribing"
    );
    assert!(backend.runner.core.ctx.env().paint_observers.is_empty());
}

#[test]
fn painted_frame_matches_capture_frame() {
    let mut backend = TestBackend::new(PaintObserverProbe);
    let seen: Rc<RefCell<Option<crate::capture::PaintedFrame>>> = Rc::default();
    let sink = Rc::clone(&seen);
    let _subscription =
        backend
            .runner
            .core
            .ctx
            .observe_painted_frames(crate::callback::Callback::new(move |painted| {
                *sink.borrow_mut() = Some(painted);
            }));
    backend.render();

    let painted = seen
        .borrow_mut()
        .take()
        .expect("render should deliver a frame");
    assert_eq!(*painted.frame, backend.capture_frame());
    assert_eq!(painted.painted_at, backend.runner.core.ctx.env().now());
}

#[cfg(feature = "ui-snapshot-png")]
struct SnapshotRequester;

#[cfg(feature = "ui-snapshot-png")]
enum SnapshotRequestMsg {
    Write(&'static str),
}

#[cfg(feature = "ui-snapshot-png")]
impl Component for SnapshotRequester {
    type Message = SnapshotRequestMsg;
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn view(&self, _ctx: &Context<Self>) -> Element {
        Text::new("snapshot requester").into()
    }

    fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
        match msg {
            SnapshotRequestMsg::Write(path) => ctx.request_ui_snapshot_to(path),
        }
        Update::none()
    }
}

impl Component for Counter {
    type Message = CounterMsg;
    type Properties = u32;
    type State = u32;

    fn create_state(&self, _props: &Self::Properties) -> Self::State {
        0
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        Text::new(format!("{}:{}", ctx.props, ctx.state)).into()
    }

    fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
        match msg {
            CounterMsg::Inc => {
                ctx.state += 1;
                Update::full()
            }
        }
    }
}

#[test]
fn update_constructors_set_expected_levels() {
    use super::UpdateLevel;

    assert_eq!(Update::none().level(), UpdateLevel::None);
    assert_eq!(Update::paint().level(), UpdateLevel::Paint);
    assert_eq!(Update::render().level(), UpdateLevel::Render);
    assert_eq!(Update::full().level(), UpdateLevel::Full);
}

#[cfg(feature = "devtools")]
#[test]
fn context_devtools_metrics_set_replace_and_clear() {
    let mut backend = TestBackend::new(DevToolsMetricsProbe);
    backend.render();
    let metrics = backend.runner.core.ctx.devtools_metrics();

    assert_eq!(
        metrics.rows.borrow().as_slice(),
        [
            crate::DevToolsMetric::new("Panes", "4"),
            crate::DevToolsMetric::new("Clients", "2"),
        ]
    );

    backend
        .update_level(DevToolsMetricsMsg::Replace)
        .expect("replace update should succeed");
    assert_eq!(
        metrics.rows.borrow().as_slice(),
        [crate::DevToolsMetric::new("Queue", "3")]
    );

    backend
        .update_level(DevToolsMetricsMsg::Clear)
        .expect("clear update should succeed");
    assert!(metrics.rows.borrow().is_empty());
}

#[cfg(not(feature = "devtools"))]
#[test]
fn context_devtools_metrics_factory_is_not_invoked_without_feature() {
    let invoked = Rc::new(Cell::new(false));
    let mut backend =
        TestBackend::new_with_props(DisabledDevToolsMetricsProbe, Rc::clone(&invoked));
    backend.render();

    assert!(!invoked.get());
}

#[cfg(not(feature = "devtools"))]
#[test]
fn context_devtools_visible_is_false_without_feature() {
    let backend = TestBackend::new_with_props(Counter, 0);

    assert!(!backend.runner.core.ctx.devtools_visible());
}

#[test]
fn scroll_view_dependency_ignores_another_scope_with_the_same_key() {
    let scroll = ScrollContext::default();
    let observed = ScrollDependency {
        identity: ScrollIdentity {
            scope: ScopeId(7),
            key: "editor".into(),
        },
        kind: ScrollDependencyKind::Metrics,
    };
    let unrelated = ScrollIdentity {
        scope: ScopeId(8),
        key: "editor".into(),
    };
    scroll.mark_view_dependency(&observed);
    scroll
        .metrics_generations
        .borrow_mut()
        .insert(observed.identity.clone(), 1);
    scroll
        .metrics_generations
        .borrow_mut()
        .insert(unrelated.clone(), 1);
    let snapshot = scroll.view_generations();

    scroll.metrics_generations.borrow_mut().insert(unrelated, 2);
    assert!(!scroll.view_dependencies_stale(&snapshot));

    scroll
        .metrics_generations
        .borrow_mut()
        .insert(observed.identity, 2);
    assert!(scroll.view_dependencies_stale(&snapshot));
}

#[cfg(feature = "ui-snapshot-png")]
#[test]
fn request_ui_snapshot_to_routes_png_extension_when_feature_enabled() {
    let mut backend = TestBackend::new(SnapshotRequester);

    // `update_level` stops short of the render that would serve the request by writing the file.
    backend
        .update_level(SnapshotRequestMsg::Write("/tmp/ui-snapshot.PNG"))
        .expect("update should succeed");

    let request = backend
        .runner
        .core
        .ctx
        .take_pending_ui_snapshot()
        .request
        .expect("snapshot request");
    match request {
        crate::ui_snapshot::UiSnapshotRequest::Write { path, format } => {
            assert_eq!(path.as_path(), std::path::Path::new("/tmp/ui-snapshot.PNG"));
            assert_eq!(format, crate::ui_snapshot::UiSnapshotFileFormat::Png);
        }
        crate::ui_snapshot::UiSnapshotRequest::Deliver(_) => panic!("expected write request"),
    }
}

#[test]
fn full_with_command_requests_full_level() {
    let update = Update::full_with_command(Command::on_ui_thread(|| {}));
    assert_eq!(update.level(), super::UpdateLevel::Full);
    assert!(update.command.is_some());
}

#[test]
fn render_with_command_requests_render_level() {
    let update = Update::render_with_command(Command::on_ui_thread(|| {}));
    assert_eq!(update.level(), super::UpdateLevel::Render);
    assert!(update.command.is_some());

    let update = Update::render_with_command(Option::<Command>::None);
    assert_eq!(update.level(), super::UpdateLevel::Render);
    assert!(update.command.is_none());
}

#[test]
fn optional_full_command_and_command_only() {
    assert_eq!(
        Update::full_with_command(Option::<Command>::None).level(),
        super::UpdateLevel::Full
    );
    assert!(!Update::full().has_command());
    let cmd = Command::on_ui_thread(|| {});
    let u = Update::full_with_command(cmd);
    assert_eq!(u.level(), super::UpdateLevel::Full);
    assert!(u.has_command());

    let cmd2 = Command::on_ui_thread(|| {});
    let u2 = Update::command_only(cmd2);
    assert_eq!(u2.level(), super::UpdateLevel::None);
    assert!(u2.has_command());
}

#[test]
fn command_message_to_unmounted_component_is_dropped() {
    let mut registry = new_registry(RuntimeId::next());
    let mut host = HostState::default();

    let epoch1 = registry.begin_epoch();
    let root1 = VStack::new()
        .child(crate::child::<Counter, _>(|| Counter, 1).key("c"))
        .into();
    let expanded1 = registry.expand_in_host(&mut host, None, root1, epoch1, Rect::default());
    registry.sweep(epoch1);

    let scope_c =
        find_first_component_scope(&expanded1).expect("expected a mounted component with key 'c'");

    // Unmount the component by rendering an empty tree.
    let epoch2 = registry.begin_epoch();
    let root2 = VStack::new().into();
    registry.expand_in_host(&mut host, None, root2, epoch2, Rect::default());
    registry.sweep(epoch2);

    // After unmount, messages to the old scope should be dropped without panic.
    let update = registry
        .update_by_scope(scope_c, Box::new(CounterMsg::Inc))
        .expect("update should not panic");
    assert_eq!(update.level(), super::UpdateLevel::None);
}

#[test]
fn splitter_expands_components_in_panes_before_layout() {
    let mut registry = new_registry(RuntimeId::next());
    let mut host = HostState::default();

    let epoch = registry.begin_epoch();
    let root = Splitter::vertical()
        .child(Frame::new().child(crate::child::<Counter, _>(|| Counter, 7).key("c")))
        .child(Text::new("patches"))
        .into();
    let expanded = registry.expand_in_host(&mut host, None, root, epoch, Rect::default());
    registry.sweep(epoch);

    assert!(!expanded.contains_unexpanded_component());
    assert!(find_first_component_scope(&expanded).is_some());
}

struct ReleaseGuard {
    tx: Option<mpsc::Sender<()>>,
}

impl Drop for ReleaseGuard {
    fn drop(&mut self) {
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(());
        }
    }
}

struct KeyedCmdComponent {
    key: Arc<str>,
    started_tx: mpsc::Sender<()>,
    release_rx: Rc<RefCell<Option<mpsc::Receiver<()>>>>,
    ran_tx: mpsc::Sender<&'static str>,
    call_count: u32,
}

enum KeyedCmdMsg {
    Trigger,
}

impl Component for KeyedCmdComponent {
    type Message = KeyedCmdMsg;
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn view(&self, _ctx: &Context<Self>) -> Element {
        Text::new("keyed").into()
    }

    fn update(&mut self, _msg: Self::Message, ctx: &mut Context<Self>) -> Update {
        self.call_count += 1;
        let key = Arc::clone(&self.key);
        let ran_tx = self.ran_tx.clone();

        if self.call_count == 1 {
            let started_tx = self.started_tx.clone();
            let release_rx = self.release_rx.borrow_mut().take().unwrap();
            Update::full_with_command(ctx.link().command_keyed(
                key,
                TaskPolicy::LatestOnly,
                move |_| {
                    let _ = started_tx.send(());
                    let _ = release_rx.recv();
                    let _ = ran_tx.send("A");
                },
            ))
        } else if self.call_count == 2 {
            Update::full_with_command(ctx.link().command_keyed(
                key,
                TaskPolicy::LatestOnly,
                move |_| {
                    let _ = ran_tx.send("B");
                },
            ))
        } else {
            Update::full_with_command(ctx.link().command_keyed(
                key,
                TaskPolicy::LatestOnly,
                move |_| {
                    let _ = ran_tx.send("C");
                },
            ))
        }
    }
}

#[test]
fn keyed_background_commands_coalesce_by_link_and_runtime() {
    let (tx, _rx, _wake) = super::CommandTx::channel();
    let clock = crate::core::runtime_env::SessionClock::new(crate::automation::ClockMode::Realtime);
    let runtime = CommandRuntime {
        tx,
        runtime_id: super::RuntimeId::next(),
        now: clock.now(),
        clock_mode: clock.mode(),
        clock,
        activity: Default::default(),
    };
    let other_runtime = CommandRuntime {
        runtime_id: super::RuntimeId::next(),
        ..runtime.clone()
    };
    let first = Link::<()>::new(ScopeId(1), runtime.runtime_id, Dispatcher::new(|_, _| {}));
    let second = Link::<()>::new(ScopeId(2), runtime.runtime_id, Dispatcher::new(|_, _| {}));
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let key = "keyed_background_commands_coalesce_by_link_and_runtime";

    first
        .command_keyed(key, TaskPolicy::LatestOnly, move |link| {
            started_tx.send(link.cancellation_token()).unwrap();
            let _ = release_rx.recv();
        })
        .run(runtime.clone());
    let token = started_rx.recv_timeout(Duration::from_secs(5)).unwrap();

    second
        .command_keyed(key, TaskPolicy::LatestOnly, |_| {})
        .run(runtime.clone());
    assert!(
        !token.is_cancelled(),
        "another component shares the string key"
    );
    let other = Link::<()>::new(
        ScopeId(1),
        other_runtime.runtime_id,
        Dispatcher::new(|_, _| {}),
    );
    other
        .command_keyed(key, TaskPolicy::LatestOnly, |_| {})
        .run(other_runtime);
    assert!(
        !token.is_cancelled(),
        "another runtime shares the string key"
    );
    first
        .command_keyed(key, TaskPolicy::LatestOnly, |_| {})
        .run(runtime);
    assert!(
        token.is_cancelled(),
        "the same component and key replace the active task"
    );
    drop(release_tx);
}

#[test]
fn keyed_command_latest_only_coalesces_pending_tasks() {
    // Use a unique key to avoid collision with other tests using the global executor.
    let key: Arc<str> = Arc::from(format!(
        "test-coalesce-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));

    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let (ran_tx, ran_rx) = mpsc::channel();

    let _guard = ReleaseGuard {
        tx: Some(release_tx),
    };

    let release_rx = Rc::new(RefCell::new(Some(release_rx)));

    let runtime_id = RuntimeId::next();
    let mut registry = new_registry(runtime_id);
    let mut host = HostState::default();

    let epoch1 = registry.begin_epoch();
    let root1 = VStack::new()
        .child(crate::child(
            move || KeyedCmdComponent {
                key: Arc::clone(&key),
                started_tx: started_tx.clone(),
                release_rx: Rc::clone(&release_rx),
                ran_tx: ran_tx.clone(),
                call_count: 0,
            },
            (),
        ))
        .into();
    let expanded1 = registry.expand_in_host(&mut host, None, root1, epoch1, Rect::default());
    registry.sweep(epoch1);

    let scope = find_first_component_scope(&expanded1).expect("expected a mounted keyed component");

    // First update: blocking task starts.
    let update1 = registry
        .update_by_scope(scope, Box::new(KeyedCmdMsg::Trigger))
        .expect("first update should succeed");
    let cmd1 = update1.command.expect("first update should have command");

    let (dummy_cmd_tx, _dummy_cmd_rx, _wake) = super::CommandTx::channel();
    let runtime = CommandRuntime {
        tx: dummy_cmd_tx,
        runtime_id,
        now: web_time::Instant::now(),
        clock_mode: crate::automation::ClockMode::Realtime,
        clock: crate::core::runtime_env::SessionClock::new(crate::automation::ClockMode::Realtime),
        activity: std::sync::Arc::new(crate::core::runtime_env::RuntimeActivity::default()),
    };
    cmd1.run(runtime.clone());

    started_rx
        .recv_timeout(Duration::from_secs(1))
        .expect("first task should start");

    // Second update: task B submitted while A is active.
    let update2 = registry
        .update_by_scope(scope, Box::new(KeyedCmdMsg::Trigger))
        .expect("second update should succeed");
    let cmd2 = update2.command.expect("second update should have command");
    cmd2.run(runtime.clone());

    // Third update: task C replaces pending B.
    let update3 = registry
        .update_by_scope(scope, Box::new(KeyedCmdMsg::Trigger))
        .expect("third update should succeed");
    let cmd3 = update3.command.expect("third update should have command");
    cmd3.run(runtime);

    // Release the active task.
    drop(_guard);

    // A ran, then C ran; B was replaced.
    assert_eq!(
        ran_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("A should run"),
        "A"
    );
    assert_eq!(
        ran_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("C should run"),
        "C"
    );
    std::assert_matches!(
        ran_rx.recv_timeout(Duration::from_millis(200)),
        Err(mpsc::RecvTimeoutError::Timeout),
        "intermediate task B should be replaced"
    );
}

#[test]
fn command_link_send_if_not_cancelled_suppresses_messages() {
    let (tx, rx, _wake) = super::CommandTx::channel();
    let token = CancellationToken::default();
    let link = CommandLink::new(
        ScopeId(7),
        tx,
        token.clone(),
        crate::core::runtime_env::SessionClock::new(crate::automation::ClockMode::Realtime),
        super::RuntimeId::next(),
        std::sync::Arc::new(crate::core::runtime_env::RuntimeActivity::default()),
    );

    token.cancel();

    assert!(!link.send_if_not_cancelled(()));
    std::assert_matches!(
        rx.recv_timeout(Duration::from_millis(50)),
        Err(mpsc::RecvTimeoutError::Timeout)
    );
}

/// `Link::command_after` must not occupy an executor worker while it waits. The executor runs 2-8
/// workers, so if delays were served by sleeping tasks, a couple of recurring timers would park
/// the pool and stall everything behind them. Saturating the pool with long timers and then
/// requiring prompt work to run proves the waiting happens elsewhere.
#[test]
fn after_does_not_occupy_executor_workers_while_waiting() {
    let runtime_id = RuntimeId::next();
    let link = Link::<()>::new(ScopeId(1), runtime_id, Dispatcher::new(|_, _| {}));
    let (cmd_tx, _cmd_rx, _wake) = super::CommandTx::channel();
    let runtime = || CommandRuntime {
        tx: cmd_tx.clone(),
        runtime_id,
        now: web_time::Instant::now(),
        clock_mode: crate::automation::ClockMode::Realtime,
        clock: crate::core::runtime_env::SessionClock::new(crate::automation::ClockMode::Realtime),
        activity: std::sync::Arc::new(crate::core::runtime_env::RuntimeActivity::default()),
    };

    // Far more long timers than the pool has workers (worker count is capped at 8).
    for _ in 0..64 {
        link.command_after(Duration::from_secs(30), |_| {})
            .run(runtime());
    }

    // Ordinary background work must still run promptly.
    let (ran_tx, ran_rx) = mpsc::channel();
    link.command(move |_| {
        let _ = ran_tx.send(());
    })
    .run(runtime());

    ran_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("pending timers must not block the executor pool");
}

#[test]
fn after_runs_the_task_once_the_delay_elapses() {
    let runtime_id = RuntimeId::next();
    let link = Link::<()>::new(ScopeId(1), runtime_id, Dispatcher::new(|_, _| {}));
    let (cmd_tx, _cmd_rx, _wake) = super::CommandTx::channel();
    let (ran_tx, ran_rx) = mpsc::channel();

    let start = std::time::Instant::now();
    link.command_after(Duration::from_millis(60), move |_| {
        let _ = ran_tx.send(());
    })
    .run(CommandRuntime {
        tx: cmd_tx,
        runtime_id,
        now: web_time::Instant::now(),
        clock_mode: crate::automation::ClockMode::Realtime,
        clock: crate::core::runtime_env::SessionClock::new(crate::automation::ClockMode::Realtime),
        activity: std::sync::Arc::new(crate::core::runtime_env::RuntimeActivity::default()),
    });

    ran_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("delayed task must run");
    assert!(
        start.elapsed() >= Duration::from_millis(50),
        "task ran before its delay elapsed"
    );
}

/// Timers must fire in due order even when queued out of order, or a short debounce submitted
/// after a long tick would be held behind it.
#[test]
fn after_fires_in_due_order_regardless_of_submission_order() {
    let runtime_id = RuntimeId::next();
    let link = Link::<()>::new(ScopeId(1), runtime_id, Dispatcher::new(|_, _| {}));
    let (cmd_tx, _cmd_rx, _wake) = super::CommandTx::channel();
    let runtime = || CommandRuntime {
        tx: cmd_tx.clone(),
        runtime_id,
        now: web_time::Instant::now(),
        clock_mode: crate::automation::ClockMode::Realtime,
        clock: crate::core::runtime_env::SessionClock::new(crate::automation::ClockMode::Realtime),
        activity: std::sync::Arc::new(crate::core::runtime_env::RuntimeActivity::default()),
    };
    let (order_tx, order_rx) = mpsc::channel();

    let late = order_tx.clone();
    link.command_after(Duration::from_millis(220), move |_| {
        let _ = late.send("late");
    })
    .run(runtime());

    let early = order_tx.clone();
    link.command_after(Duration::from_millis(40), move |_| {
        let _ = early.send("early");
    })
    .run(runtime());

    assert_eq!(
        order_rx.recv_timeout(Duration::from_secs(5)).unwrap(),
        "early",
        "a shorter delay submitted second must still fire first"
    );
    assert_eq!(
        order_rx.recv_timeout(Duration::from_secs(5)).unwrap(),
        "late"
    );
}

#[test]
fn paint_with_command_preserves_paint_and_accepts_none() {
    for command in [None, Some(Command::on_ui_thread(|| {}))] {
        let owns_command = command.is_some();
        let update = Update::paint_with_command(command);

        assert_eq!(update.level(), super::UpdateLevel::Paint);
        assert_eq!(update.command.is_some(), owns_command);
    }
}

#[test]
fn merging_updates_preserves_the_strongest_level_and_each_command_owner() {
    let constructors: [fn() -> Update; 4] =
        [Update::none, Update::paint, Update::render, Update::full];
    for left in constructors {
        for right in constructors {
            for command_owner in 0..=2 {
                let mut a = left();
                let mut b = right();
                if command_owner == 1 {
                    a.command = Some(Command::on_ui_thread(|| {}));
                }
                if command_owner == 2 {
                    b.command = Some(Command::on_ui_thread(|| {}));
                }
                let expected = a.level().max(b.level());
                let update = a.merge(b);
                assert_eq!(update.level(), expected);
                assert_eq!(update.command.is_some(), command_owner != 0);
            }
        }
    }
}

#[test]
fn merged_commands_execute_in_order_without_being_dropped() {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let make = |n| {
        let seen = seen.clone();
        Command::on_ui_thread(move || seen.borrow_mut().push(n))
    };
    let update = Update::command_only(make(1))
        .merge(Update::paint_with_command(make(2)))
        .merge(Update::render_with_command(make(3)));
    assert_eq!(update.level(), super::UpdateLevel::Render);
    let (tx, _rx, _wake) = super::CommandTx::channel();
    update.command.unwrap().run(CommandRuntime {
        tx,
        runtime_id: super::RuntimeId::next(),
        now: web_time::Instant::now(),
        clock_mode: crate::automation::ClockMode::Controlled,
        clock: crate::core::runtime_env::SessionClock::new(
            crate::automation::ClockMode::Controlled,
        ),
        activity: Arc::new(crate::core::runtime_env::RuntimeActivity::default()),
    });
    assert_eq!(*seen.borrow(), [1, 2, 3]);
}

#[cfg(feature = "terminal-core")]
#[test]
fn commands_widen_terminal_damage_updates_to_paint_in_both_merge_orders() {
    for terminal in [Update::terminal_paint, Update::terminal_graphics] {
        let level = terminal().level();
        assert_eq!(terminal().merge(Update::none()).level(), level);
        assert_eq!(Update::none().merge(terminal()).level(), level);
        assert_eq!(
            terminal().merge(Update::paint()).level(),
            super::UpdateLevel::Paint
        );
        assert_eq!(
            terminal().merge(Update::render()).level(),
            super::UpdateLevel::Render
        );
        for reverse in [false, true] {
            let command = Update::command_only(Command::on_ui_thread(|| {}));
            let update = if reverse {
                command.merge(terminal())
            } else {
                terminal().merge(command)
            };
            assert_eq!(update.level(), super::UpdateLevel::Paint);
            assert!(update.command.is_some());
        }
    }
}

#[test]
fn runtime_executes_paint_commands_without_promoting_the_update() {
    struct Probe(Rc<Cell<usize>>);
    impl Component for Probe {
        type Message = ();
        type Properties = ();
        type State = ();
        fn create_state(&self, _: &()) {}
        fn view(&self, _: &Context<Self>) -> Element {
            Text::new("retained").into()
        }
        fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
            let count = self.0.clone();
            Update::paint_with_command(Command::on_ui_thread(move || count.set(count.get() + 1)))
        }
    }
    let count = Rc::new(Cell::new(0));
    let mut backend = TestBackend::new(Probe(count.clone()));
    assert_eq!(backend.update_level(()).unwrap(), super::UpdateLevel::Paint);
    assert_eq!(count.get(), 1);
}
