//! Interactions measured from input to presented frame. Run with `python3 scripts/perf_gate.py`.
//!
//! Built with `alloc-probe` it counts allocations, damage and waits on a controlled clock.
//! Without the feature it leaves the allocator alone and samples elapsed time instead.
//! Keep the fixture compatible with older revisions: `perf_gate.py time` copies it into the base.
#![cfg(all(
    test,
    feature = "markdown",
    feature = "terminal",
    feature = "syntax-lipan"
))]

use std::cell::RefCell;
use std::fmt::Display;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tui_lipan::host::{
    BoxedHostedApp, Damage, HostEvent, HostPointer, HostPointerKind, HostProfile, HostSize,
    HostedApp, PixelSize, PresentOutcome, PresentationFrame, Wait,
};
use tui_lipan::prelude::*;
use tui_lipan::{
    ClockMode, InputEvent, ListEvent, PaintSubscription, PaintedFrame, TerminalScreenHandle,
};

const WIDTH: u16 = 120;
const HEIGHT: u16 = 40;
const WARMUP: usize = 16;
const COUNTED: usize = 32;
const TIMED: usize = 200;
/// How finely the host's sleep looks for a wake. It never advances the app without one.
const TICK: Duration = Duration::from_millis(1);
/// An interaction that shows nothing by now is broken rather than slow.
const GIVE_UP: Duration = Duration::from_secs(1);
/// An app that takes more turns than this without letting time pass is spinning.
const MAX_TURNS: usize = 32;

#[cfg(feature = "alloc-probe")]
mod counter {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;

    use tui_lipan::alloc_probe::{BUCKETS, NAMES, OTHER, bucket};

    /// Allocations outside the probe's buckets are split by what the host asked for.
    pub const EVENTS: usize = OTHER as usize;
    pub const PAINT: usize = BUCKETS;
    const PHASES: usize = BUCKETS + 1;

    pub type Counts = [(u64, u64); PHASES];

    // Only the UI thread is counted, so timers and other threads cannot add noise.
    thread_local! {
        static COUNTS: [Cell<(u64, u64)>; PHASES] = const { [const { Cell::new((0, 0)) }; PHASES] };
        static STAGE: Cell<usize> = const { Cell::new(EVENTS) };
        static PAUSED: Cell<bool> = const { Cell::new(false) };
    }

    struct Counting;

    #[global_allocator]
    static ALLOCATOR: Counting = Counting;

    fn count(bytes: usize) {
        if PAUSED.get() {
            return;
        }
        let phase = match bucket() {
            OTHER => STAGE.get(),
            bucket => usize::from(bucket),
        };
        COUNTS.with(|counts| {
            let (calls, total) = counts[phase].get();
            counts[phase].set((calls + 1, total + bytes as u64));
        });
    }

    // SAFETY: All operations and their arguments are forwarded unchanged to System. The counters
    // are const-initialized cells without destructors, so they neither allocate nor panic.
    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            count(layout.size());
            unsafe { System.alloc(layout) }
        }
        unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
            count(layout.size());
            unsafe { System.alloc_zeroed(layout) }
        }
        unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
            count(size);
            unsafe { System.realloc(ptr, layout, size) }
        }
        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            unsafe { System.dealloc(ptr, layout) }
        }
    }

    pub fn stage(stage: usize) {
        STAGE.set(stage);
    }

    pub fn pause(paused: bool) {
        PAUSED.set(paused);
    }

    pub fn read() -> Counts {
        COUNTS.with(|counts| std::array::from_fn(|i| counts[i].get()))
    }

    pub fn name(phase: usize) -> &'static str {
        match phase {
            EVENTS => "events and update",
            PAINT => "paint and rest of frame",
            _ => NAMES[phase],
        }
    }
}

#[cfg(not(feature = "alloc-probe"))]
mod counter {
    pub const EVENTS: usize = 0;
    pub const PAINT: usize = 1;
    pub fn stage(_: usize) {}
    pub fn pause(_: bool) {}
}

/// A deliberate fault, to prove what the gate catches and what it ignores.
#[derive(Clone, Copy, PartialEq)]
enum Fault {
    None,
    /// Build the view of the typing workload twice.
    Allocations,
    /// Restyle the typing workload's document on each key.
    Damage,
    /// Answer a typed key 20 ms later.
    Wait,
    /// Lose a millisecond of real time in every interaction. Counts must not notice.
    Time,
}

impl Fault {
    fn from_env() -> Self {
        match std::env::var("PERF_GATE_FAULT").as_deref() {
            Err(_) => Self::None,
            Ok("allocations") => Self::Allocations,
            Ok("damage") => Self::Damage,
            Ok("wait") => Self::Wait,
            Ok("time") => Self::Time,
            Ok(other) => panic!("unknown PERF_GATE_FAULT {other:?}"),
        }
    }
}

/// Learns when the app's clock started, which is what its deadlines are measured from.
#[derive(Clone, Default)]
struct Origin(Rc<RefCell<(Option<Instant>, Option<PaintSubscription>)>>);

impl Origin {
    /// Call from `init`. The clock stands still until the first frame, so its time is the start.
    fn observe<C: Component>(&self, ctx: &mut Context<C>) {
        let origin = self.0.clone();
        let painted = Callback::new(move |frame: PaintedFrame| {
            origin.borrow_mut().0.get_or_insert(frame.painted_at);
        });
        let subscription = ctx.observe_painted_frames(painted);
        self.0.borrow_mut().1 = Some(subscription);
    }

    /// The start, once the first frame is painted. Stops observing, which costs a capture.
    fn take(&self) -> Option<Instant> {
        let subscription = self.0.borrow_mut().1.take();
        drop(subscription);
        self.0.borrow().0
    }
}

/// A sidebar, a document, a prompt and a status line that reports what the app handled.
struct Workspace {
    fault: Fault,
    focus: &'static str,
    rows: Rc<[ListItem]>,
    document: Arc<str>,
    origin: Origin,
}

#[derive(Clone, Default)]
struct WorkspaceState {
    value: Arc<str>,
    cursor: usize,
    selected: usize,
}

#[derive(Clone)]
enum WorkspaceMsg {
    Edited(InputEvent),
    Late(InputEvent),
    Selected(usize),
}

impl Workspace {
    fn new(origin: &Origin, fault: Fault, focus: &'static str) -> Self {
        Self {
            fault,
            focus,
            rows: (0..2_000)
                .map(|i| ListItem::from(format!("src/module_{}/file_{i}.rs", i % 17)))
                .collect(),
            document: message(0).repeat(4).into(),
            origin: origin.clone(),
        }
    }

    fn layout(&self, ctx: &Context<Self>) -> Element {
        let state = &ctx.state;
        let mut body = DocumentView::new(self.document.clone()).markdown();
        if self.fault == Fault::Damage && state.value.len() % 2 == 1 {
            body = body.style(Style::new().bg(Color::Blue));
        }
        VStack::new()
            .child(
                HStack::new()
                    .height(Length::Flex(1))
                    .child(
                        List::new()
                            .items_rc(self.rows.clone())
                            .selected(state.selected)
                            .border(true)
                            .title("Files")
                            .width(Length::Px(36))
                            .on_select(
                                ctx.link()
                                    .callback(|e: ListEvent| WorkspaceMsg::Selected(e.index)),
                            )
                            .key("files"),
                    )
                    .child(body),
            )
            .child(
                Input::new(state.value.clone())
                    .cursor(state.cursor)
                    .on_change(ctx.link().callback(WorkspaceMsg::Edited))
                    .key("prompt"),
            )
            .child(Text::new(format!(
                "typed {} selected {}",
                state.value.len(),
                state.selected
            )))
            .into()
    }
}

impl Component for Workspace {
    type Properties = ();
    type State = WorkspaceState;
    type Message = WorkspaceMsg;

    fn create_state(&self, _: &()) -> WorkspaceState {
        WorkspaceState::default()
    }

    fn init(&mut self, ctx: &mut Context<Self>) -> Update {
        self.origin.observe(ctx);
        ctx.request_focus(self.focus);
        Update::none()
    }

    fn update(&mut self, msg: WorkspaceMsg, ctx: &mut Context<Self>) -> Update {
        match msg {
            WorkspaceMsg::Edited(event) if self.fault == Fault::Wait => {
                let delay = Duration::from_millis(20);
                return Update::command_only(ctx.link().command_after(delay, move |link| {
                    link.send(WorkspaceMsg::Late(event));
                }));
            }
            WorkspaceMsg::Edited(event) | WorkspaceMsg::Late(event) => {
                ctx.state.value = event.value;
                ctx.state.cursor = event.cursor;
            }
            WorkspaceMsg::Selected(index) => ctx.state.selected = index,
        }
        Update::render()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        if self.fault == Fault::Allocations {
            std::hint::black_box(self.layout(ctx));
        }
        self.layout(ctx)
    }
}

/// A transcript of Markdown messages. Each key appends a chunk to the last one.
struct Transcript {
    follow: bool,
    messages: Vec<Arc<str>>,
    origin: Origin,
}

impl Transcript {
    fn new(origin: &Origin, follow: bool) -> Self {
        Self {
            follow,
            messages: (0..160).map(|i| message(i).into()).collect(),
            origin: origin.clone(),
        }
    }
}

fn message(i: usize) -> String {
    let body = [
        "## Timeline\n\nRetries rose from **0.2%** to 3.8% after the deploy in `us-east-1`.\n\n- service: gateway\n- action: drained bad replicas",
        "| Step | Duration | Result |\n|:-----|---------:|:-------|\n| lint | 00:01:23 | ok |\n| test | 00:04:41 | ok |",
        "```rust\nfn visible(rows: usize, view: usize) -> usize {\n    rows.saturating_sub(view / 2)\n}\n```\n\nA longer paragraph follows the code, so that it has to wrap in a viewport of ordinary width.",
        "> Scrolling stays smooth near the top.\n\nCompare *warm* and cold layout, then read the [runbook](https://example.invalid).",
    ][i % 4];
    format!("Message {i}\n\n{body}\n")
}

impl Component for Transcript {
    type Properties = ();
    type State = usize;
    type Message = ();

    fn create_state(&self, _: &()) -> usize {
        0
    }

    fn init(&mut self, ctx: &mut Context<Self>) -> Update {
        self.origin.observe(ctx);
        Update::none()
    }

    fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn on_key(&mut self, _: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        ctx.state += 1;
        let reply = self.messages.last_mut().unwrap();
        *reply = format!("{reply} and then `step` ends **chunk{}**", ctx.state).into();
        KeyUpdate::handled(Update::render())
    }

    fn view(&self, _: &Context<Self>) -> Element {
        let scroll = if self.follow {
            ScrollView::new().scroll_to_bottom()
        } else {
            ScrollView::new()
        };
        scroll
            .scrollbar(true)
            .gap(1)
            .children(self.messages.iter().enumerate().map(|(i, body)| {
                Frame::new()
                    .border(true)
                    .height(Length::Auto)
                    .child(
                        DocumentView::new(body.clone())
                            .markdown()
                            .height(Length::Auto)
                            .border(false)
                            .scrollbar(false)
                            .wrap(true),
                    )
                    .key(format!("message-{i}"))
            }))
            .into()
    }
}

/// The search index lives in the app. Each hit lies outside the previous lazy window.
const HITS: [usize; 4] = [95_000, 22_301, 80_002, 40_003];

struct LongTranscript {
    origin: Origin,
    first: usize,
    target: Option<usize>,
    reply: Option<Arc<str>>,
}

impl LongTranscript {
    const FIRST: usize = 16_384;
    const END: usize = Self::FIRST + 100_000;

    fn new(origin: &Origin, follow: bool) -> Self {
        Self {
            origin: origin.clone(),
            first: Self::FIRST,
            target: None,
            reply: follow.then(|| "Implementation\n\n```rust\nfn steps() {\n".into()),
        }
    }
}

impl Component for LongTranscript {
    type Properties = ();
    type State = usize;
    type Message = ();

    fn create_state(&self, _: &()) -> usize {
        0
    }

    fn init(&mut self, ctx: &mut Context<Self>) -> Update {
        self.origin.observe(ctx);
        Update::none()
    }

    fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        match key.code {
            KeyCode::F(3) => {
                self.target = Some(HITS[ctx.state % HITS.len()]);
                ctx.state += 1;
            }
            KeyCode::Down => self.target = self.target.map(|id| id + 1),
            KeyCode::F(7) => {
                // Older history arrives. No scroll command should be needed to keep our place.
                self.first -= 256;
                self.target = None;
            }
            KeyCode::F(8) => {
                ctx.state += 1;
                let reply = self.reply.as_mut().unwrap();
                *reply = format!("{reply}    let chunk{} = true;\n", ctx.state).into();
            }
            _ => return KeyUpdate::unhandled(Update::none()),
        }
        KeyUpdate::handled(Update::render())
    }

    fn view(&self, _: &Context<Self>) -> Element {
        let first = self.first;
        let reply = self.reply.clone();
        let scroll = ScrollView::new()
            .estimated_child_height(6)
            .scrollbar(true)
            .lazy_children_indexed(
                Self::END - first,
                move |i| format!("msg-{}", i + first).into(),
                move |key| {
                    key.as_ref()
                        .strip_prefix("msg-")?
                        .parse::<usize>()
                        .ok()?
                        .checked_sub(first)
                },
                move |i| {
                    let id = first + i;
                    let body = if id == Self::END - 1 {
                        reply.clone().unwrap_or_else(|| message(id).into())
                    } else {
                        message(id).into()
                    };
                    DocumentView::new(body)
                        .markdown()
                        .scrollbar(false)
                        .focusable(false)
                        .shared_selection_id("thread")
                        .into()
                },
            );
        if self.reply.is_some() {
            return scroll.scroll_to_bottom().into();
        }
        let scroll = match self.target {
            Some(id) => scroll.scroll_to_key(format!("msg-{id}")),
            None => scroll,
        };
        // Loading older history leaves the viewport unchanged. Present a count
        // so the host can tell that the load has completed.
        VStack::new()
            .child(scroll)
            .child(Text::new(format!("{} messages", Self::END - first)))
            .into()
    }
}

/// Four terminals that other programs write to.
struct Panes {
    screens: [TerminalScreenHandle; 4],
    origin: Origin,
}

impl Component for Panes {
    type Properties = ();
    type State = ();
    type Message = ();

    fn create_state(&self, _: &()) {}

    fn init(&mut self, ctx: &mut Context<Self>) -> Update {
        self.origin.observe(ctx);
        Update::none()
    }

    fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _: &Context<Self>) -> Element {
        let row = |i: usize| {
            HStack::new()
                .height(Length::Flex(1))
                .children(self.screens[i..i + 2].iter().map(|screen| {
                    Terminal::new()
                        .screen(screen.clone())
                        .cursor_blinking(false)
                        .scrollbar(false)
                        .into()
                }))
        };
        VStack::new().child(row(0)).child(row(2)).into()
    }
}

/// What has to be on the screen before an interaction counts as answered.
#[derive(Debug)]
enum Expect {
    Text(String),
    FirstRow(String),
    Code(String),
    AnyChange,
    /// The interaction changes nothing, so painting at all is the regression.
    Nothing,
}

type Step = Box<dyn FnMut(usize) -> (Option<HostEvent>, Expect)>;

struct Workload {
    name: &'static str,
    app: BoxedHostedApp,
    /// How many milliseconds after the start of a step the next one starts. Counting from the
    /// answer instead would let a late frame delay the next step and hide in an unchanged wait.
    period: fn(usize) -> u64,
    step: Step,
    /// The current interaction. Zero is the start of the app.
    number: usize,
    origin: Origin,
    started: Option<Instant>,
    elapsed: Duration,
    woken: Arc<AtomicBool>,
    /// Turns since time last passed.
    turns: usize,
    slow: bool,
}

impl Workload {
    fn new<C: Component<Properties = ()> + 'static>(
        name: &'static str,
        period: fn(usize) -> u64,
        component: impl FnOnce(&Origin) -> C,
        step: impl FnMut(usize) -> (Option<HostEvent>, Expect) + 'static,
    ) -> Self {
        let cell = PixelSize {
            width: 9,
            height: 18,
        };
        let mut profile = HostProfile::new(WIDTH, HEIGHT, cell);
        profile.clock = ClockMode::Controlled;
        let origin = Origin::default();
        let app = HostedApp::new(App::new(), component(&origin), (), profile, ())
            .unwrap_or_else(|error| panic!("{name}: {error}"));
        let mut app = BoxedHostedApp::new(app);
        let woken = Arc::new(AtomicBool::new(false));
        let wake = woken.clone();
        app.set_waker(Arc::new(move || wake.store(true, Ordering::Release)));
        Self {
            name,
            app,
            period,
            step: Box::new(step),
            number: 0,
            origin,
            started: None,
            elapsed: Duration::ZERO,
            woken,
            turns: 0,
            slow: false,
        }
    }
}

fn key(code: KeyCode) -> Option<HostEvent> {
    Some(HostEvent::Key(KeyEvent::new(code, KeyMods::NONE)))
}

fn workloads(fault: Fault) -> Vec<Workload> {
    let screens: [_; 4] = std::array::from_fn(|_| {
        let mut screen = TerminalScreen::new(HEIGHT / 2, WIDTH / 2, 2_000);
        screen.process_bytes("\x1b[32m✓\x1b[0m warm\r\n".repeat(2_100).as_bytes());
        Rc::new(RefCell::new(screen))
    });
    let handles = screens.clone().map(TerminalScreenHandle::new);
    let mut all = vec![
        Workload::new(
            "type_in_prompt",
            |_| 100,
            |origin| Workspace::new(origin, fault, "prompt"),
            |i| {
                let letter = char::from(b'a' + (i % 26) as u8);
                let shown = Expect::Text(format!("typed {i} selected"));
                (key(KeyCode::Char(letter)), shown)
            },
        ),
        // Repeats arrive faster than frames. Input must not wait for the frame clock.
        Workload::new(
            "hold_arrow_in_list",
            |_| 3,
            |origin| Workspace::new(origin, Fault::None, "files"),
            |i| (key(KeyCode::Down), Expect::Text(format!("selected {i} "))),
        ),
        Workload::new(
            "hover_static_text",
            |_| 100,
            |origin| Workspace::new(origin, Fault::None, "files"),
            |i| {
                let column = 40 + (i % 60) as u16;
                let moved = HostPointer::new(HostPointerKind::Moved, column, 10);
                (Some(HostEvent::Pointer(moved)), Expect::Nothing)
            },
        ),
        Workload::new(
            "wheel_transcript",
            |_| 100,
            |origin| Transcript::new(origin, false),
            |_| {
                let wheel = HostPointer::new(HostPointerKind::ScrollDown, 20, 20);
                (Some(HostEvent::Pointer(wheel)), Expect::AnyChange)
            },
        ),
        Workload::new(
            "stream_reply",
            |_| 100,
            |origin| Transcript::new(origin, true),
            |i| (key(KeyCode::F(8)), Expect::Text(format!("chunk{i}"))),
        ),
        Workload::new(
            "resize_transcript",
            |_| 100,
            |origin| Transcript::new(origin, true),
            |i| {
                let columns = WIDTH - (i % 2) as u16 * 20;
                let size = HostSize::new(columns, HEIGHT);
                (Some(HostEvent::Resize(size)), Expect::AnyChange)
            },
        ),
        Workload::new(
            "navigate_lazy_transcript",
            |_| 100,
            |origin| LongTranscript::new(origin, false),
            |i| {
                let cycle = (i - 1) / 4;
                let hit = HITS[cycle % HITS.len()];
                let top = |id| Expect::FirstRow(format!("Message {id} "));
                match (i - 1) % 4 {
                    0 => (key(KeyCode::F(3)), top(hit)),
                    1 => (key(KeyCode::Down), top(hit + 1)),
                    2 => (key(KeyCode::F(7)), top(hit + 1)),
                    _ => {
                        let width = if cycle.is_multiple_of(2) { 64 } else { WIDTH };
                        (
                            Some(HostEvent::Resize(HostSize::new(width, HEIGHT))),
                            Expect::AnyChange,
                        )
                    }
                }
            },
        ),
        Workload::new(
            "stream_lazy_code",
            |_| 100,
            |origin| LongTranscript::new(origin, true),
            |i| {
                (
                    key(KeyCode::F(8)),
                    Expect::Code(format!("let chunk{i} = true;")),
                )
            },
        ),
        // Lines come in pairs. The first shows at once, the second waits for the frame clock.
        Workload::new(
            "terminal_log_line",
            |i| if i % 2 == 1 { 3 } else { 100 },
            |origin| Panes {
                screens: handles,
                origin: origin.clone(),
            },
            move |i| {
                let line = format!("\x1b[32m✓\x1b[0m job {i} \x1b[36mdone\x1b[0m\r\n");
                screens[0].borrow_mut().process_bytes(line.as_bytes());
                (None, Expect::Text(format!("job {i} done")))
            },
        ),
    ];
    for workload in &mut all {
        workload.slow = fault == Fault::Time;
    }
    all
}

/// What one interaction cost.
#[derive(Default)]
struct Sample {
    frames: u64,
    cells: u64,
    waited: Duration,
    busy: Duration,
}

fn damaged_cells(frame: &PresentationFrame<'_>) -> u64 {
    let surfaces = frame.surfaces.iter();
    surfaces
        .map(|surface| match surface.damage {
            Damage::Full => u64::from(surface.cells.height()) * u64::from(surface.cells.width()),
            Damage::Rows(rows) => rows.iter().map(|row| row.columns.len() as u64).sum(),
        })
        .sum()
}

fn shows(frame: &PresentationFrame<'_>, expected: &str) -> bool {
    frame.surfaces.iter().any(|surface| {
        (surface.cells.rows())
            .any(|row| (row.map(|c| c.symbol()).collect::<String>() + " ").contains(expected))
    })
}

/// The host's side. It advances the app only when it dispatched something, was woken, presented a
/// frame or reached the deadline the app asked for, as a real host does.
impl Workload {
    fn fail(&self, problem: impl Display) -> ! {
        panic!("{} step {}: {problem}", self.name, self.number)
    }

    /// Advance once and present the frame if one is due. `None` once a frame answers `expect`,
    /// otherwise what the app waits for.
    fn turn(&mut self, sample: &mut Sample, expect: &Expect) -> Option<Wait> {
        self.turns += 1;
        if self.turns > MAX_TURNS {
            self.fail(format!("took {MAX_TURNS} turns without letting time pass"));
        }
        self.woken.store(false, Ordering::Release);
        let start = Instant::now();
        counter::stage(counter::EVENTS);
        let wait = match self.app.advance() {
            Ok(wait) => wait,
            Err(error) => self.fail(error),
        };
        if wait != Wait::Now {
            sample.busy += start.elapsed();
            return Some(wait);
        }
        counter::stage(counter::PAINT);
        let frame = match self.app.frame() {
            Ok(frame) => frame,
            Err(error) => panic!("{} step {}: {error}", self.name, self.number),
        };
        counter::stage(counter::EVENTS);
        sample.busy += start.elapsed();
        let Some(frame) = frame else {
            return Some(Wait::Now);
        };
        let cells = damaged_cells(&frame);
        sample.frames += 1;
        sample.cells += cells;
        let answered = match expect {
            Expect::Text(text) => uncounted(|| shows(&frame, text)),
            Expect::FirstRow(text) => uncounted(|| {
                frame.surfaces.iter().any(|s| {
                    s.cells
                        .row(0)
                        .map(|c| c.symbol())
                        .collect::<String>()
                        .contains(text)
                })
            }),
            Expect::Code(text) => uncounted(|| {
                frame.surfaces.iter().any(|s| {
                    s.cells.rows().any(|row| {
                        let line = row.clone().map(|c| c.symbol()).collect::<String>();
                        let Some(start) = line.find(text) else {
                            return false;
                        };
                        // ASCII fixture. Ignore scrollbar and indentation when checking tokens.
                        let mut colors = row
                            .skip(start)
                            .take(text.len())
                            .filter(|c| !c.symbol().trim().is_empty())
                            .map(|c| c.fg());
                        let first = colors.next();
                        colors.any(|color| Some(color) != first)
                    })
                })
            }),
            Expect::AnyChange => cells > 0,
            Expect::Nothing => false,
        };
        let generation = frame.generation;
        self.app.presented(generation, PresentOutcome::Presented);
        (!answered).then_some(Wait::Now)
    }

    /// Let time pass until the app is due, something wakes it or `limit` is over.
    fn sleep(&mut self, wait: Wait, limit: Duration) -> Duration {
        let due = match (wait, self.started) {
            (Wait::Now, _) => return Duration::ZERO,
            (Wait::Until(at), Some(started)) => {
                limit.min(at.saturating_duration_since(started + self.elapsed))
            }
            (Wait::Idle, _) => limit,
            (Wait::Until(_), None) => self.fail("has a deadline before its first frame"),
            (Wait::Exit, _) => self.fail("exited"),
        };
        let mut slept = Duration::ZERO;
        while slept < due && !self.woken.load(Ordering::Acquire) {
            let tick = TICK.min(due - slept);
            self.app.advance_clock(tick);
            slept += tick;
        }
        if !slept.is_zero() {
            self.turns = 0;
            self.elapsed += slept;
        }
        slept
    }

    /// Show the first frame and let the app come to rest, without letting time pass.
    fn start(&mut self) {
        let mut sample = Sample::default();
        while self.turn(&mut sample, &Expect::Nothing) == Some(Wait::Now) {}
        self.started = self.origin.take();
        if self.started.is_none() {
            self.fail("painted no first frame");
        }
    }

    fn interact(&mut self) -> Sample {
        self.number += 1;
        let mut sample = Sample::default();
        let (event, expect) = uncounted(|| (self.step)(self.number));
        let start = Instant::now();
        if let Some(event) = event {
            self.app.dispatch(event);
        }
        if self.slow {
            std::thread::sleep(Duration::from_millis(1));
        }
        sample.busy += start.elapsed();
        if !matches!(expect, Expect::Nothing) {
            while let Some(wait) = self.turn(&mut sample, &expect) {
                if sample.waited >= GIVE_UP {
                    self.fail(format!("no answer after {GIVE_UP:?}, expected {expect:?}"));
                }
                sample.waited += self.sleep(wait, GIVE_UP - sample.waited);
            }
        }
        // What follows the answer, such as an animation, belongs to the interaction as well.
        let answered = sample.busy;
        let period = Duration::from_millis((self.period)(self.number));
        let mut rest = period.saturating_sub(sample.waited);
        while !rest.is_zero() {
            let wait = self.turn(&mut sample, &Expect::Nothing);
            rest -= self.sleep(wait.unwrap_or(Wait::Now), rest);
        }
        if !matches!(expect, Expect::Nothing) {
            sample.busy = answered;
        }
        sample
    }
}

/// Run the fixture's own work without charging the framework for it.
fn uncounted<T>(work: impl FnOnce() -> T) -> T {
    counter::pause(true);
    let value = work();
    counter::pause(false);
    value
}

#[cfg(feature = "alloc-probe")]
fn measure(w: &mut Workload) -> Value {
    let mut samples = Vec::with_capacity(COUNTED);
    let before = counter::read();
    for _ in 0..COUNTED {
        samples.push(w.interact());
    }
    let after = counter::read();
    let counts: counter::Counts =
        std::array::from_fn(|i| (after[i].0 - before[i].0, after[i].1 - before[i].1));
    let phases: serde_json::Map<_, _> = (counts.iter().enumerate())
        .filter(|(_, count)| count.0 > 0)
        .map(|(i, count)| (counter::name(i).into(), json!([count.0, count.1])))
        .collect();
    let sum = |field: fn(&Sample) -> u64| samples.iter().map(field).sum::<u64>();
    json!({
        "metrics": {
            "allocations": counts.iter().map(|c| c.0).sum::<u64>(),
            "allocated_bytes": counts.iter().map(|c| c.1).sum::<u64>(),
            "frames": sum(|s| s.frames),
            "damaged_cells": sum(|s| s.cells),
            "wait_us": sum(|s| s.waited.as_micros() as u64),
        },
        "phases": phases,
    })
}

#[cfg(not(feature = "alloc-probe"))]
fn measure(w: &mut Workload) -> Value {
    let mut ns: Vec<_> = (0..TIMED)
        .map(|_| w.interact().busy.as_nanos() as u64)
        .collect();
    ns.sort_unstable();
    json!({"p50_ns": ns[TIMED / 2], "p95_ns": ns[TIMED * 95 / 100]})
}

#[test]
fn perf_gate() {
    let steps = if cfg!(feature = "alloc-probe") {
        COUNTED
    } else {
        TIMED
    };
    let mut results = serde_json::Map::new();
    for mut w in workloads(Fault::from_env()) {
        eprintln!("running {}", w.name);
        w.start();
        for _ in 0..WARMUP {
            w.interact();
        }
        results.insert(w.name.into(), measure(&mut w));
    }
    let report = json!({"interactions": steps, "workloads": results});
    match std::env::var_os("PERF_GATE_RESULT") {
        Some(path) => std::fs::write(path, report.to_string()).unwrap(),
        None => println!("{report:#}"),
    }
}
