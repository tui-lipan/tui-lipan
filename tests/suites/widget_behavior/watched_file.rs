#[allow(dead_code)]
#[path = "../../../examples/watched_file.rs"]
mod recipe;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tui_lipan::prelude::*;
use tui_lipan::{
    AutomationOptions, AutomationSession, AutomationStep, FileChange, Selector, TestBackend,
    WaitCondition, WatchedFile,
};

const TIMEOUT: Duration = Duration::from_secs(5);

fn save(path: &Path, contents: &str) {
    let temporary = path.with_extension("tmp");
    fs::write(&temporary, contents).unwrap();
    fs::rename(&temporary, path).unwrap();
}

fn wait_for<C: Component>(
    backend: &mut TestBackend<C>,
    what: &str,
    ready: impl Fn(&C::State) -> bool,
) {
    let deadline = Instant::now() + TIMEOUT;
    while !ready(backend.state()) {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(1));
        backend.pump().unwrap();
    }
}

fn wait_for_text<C: Component>(backend: &mut TestBackend<C>, text: &str) {
    let deadline = Instant::now() + TIMEOUT;
    while !backend.capture_frame().plain_text().contains(text) {
        assert!(Instant::now() < deadline, "timed out waiting for `{text}`");
        std::thread::sleep(Duration::from_millis(1));
        backend.pump().unwrap();
    }
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyMods::default())
}

fn parse_number(text: &str) -> std::result::Result<u32, std::num::ParseIntError> {
    text.trim().parse()
}

/// Holds delivered changes instead of applying them, so a test decides when they arrive.
struct Numbers {
    path: PathBuf,
    watches: usize,
    in_use: Arc<()>,
}

struct NumbersState {
    files: Vec<WatchedFile<u32>>,
    held: Vec<FileChange<u32>>,
    ponged: bool,
}

enum Msg {
    Change(FileChange<u32>),
    Watch,
    Pong,
}

impl Numbers {
    fn new(path: &Path) -> Self {
        Self {
            path: path.to_path_buf(),
            watches: 1,
            in_use: Arc::new(()),
        }
    }

    fn file(&self) -> WatchedFile<u32> {
        let in_use = Arc::clone(&self.in_use);
        WatchedFile::new(&self.path, 0, move |text| {
            let _ = &in_use;
            parse_number(text)
        })
        .debounce(Duration::ZERO)
        .retry_for(Duration::ZERO)
    }
}

impl Component for Numbers {
    type Properties = ();
    type State = NumbersState;
    type Message = Msg;

    fn create_state(&self, _props: &()) -> NumbersState {
        NumbersState {
            files: (0..self.watches).map(|_| self.file()).collect(),
            held: Vec::new(),
            ponged: false,
        }
    }

    fn init(&mut self, ctx: &mut Context<Self>) -> Update {
        ctx.state.files.iter_mut().for_each(WatchedFile::load);
        for _ in 0..self.watches {
            ctx.link().send(Msg::Watch);
        }
        Update::none()
    }

    fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
        match msg {
            Msg::Change(change) => ctx.state.held.push(change),
            Msg::Watch => {
                let file = ctx.state.files.pop().unwrap();
                let command = file.watch(ctx.link(), Msg::Change);
                ctx.state.files.insert(0, file);
                return Update::command_only(command);
            }
            Msg::Pong => {
                ctx.state.ponged = true;
                return Update::render();
            }
        }
        Update::none()
    }

    fn on_key(&mut self, _key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        KeyUpdate::handled(Update::command_only(
            ctx.link().command(|link| link.send(Msg::Pong)),
        ))
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        Text::new(if ctx.state.ponged { "pong" } else { "" }).into()
    }
}

#[test]
fn recipe_changes_layout_and_labels_around_live_controls() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("view.json");
    save(&path, "{");
    let mut backend = TestBackend::new(recipe::Notes {
        view_path: path.clone(),
        live: true,
    });
    backend.render();
    let rect = |backend: &TestBackend<recipe::Notes>, key: &'static str| {
        backend.rect_of_key(&Key::from(key)).unwrap()
    };
    assert!(rect(&backend, "editor").y < rect(&backend, "notes").y);

    assert!(backend.focus_key(&Key::from("draft")));
    backend.send_text("buy milk").unwrap();
    for _ in 0.."milk".len() {
        backend.send_key(key(KeyCode::Left)).unwrap();
    }
    save(
        &path,
        r#"{"title":"Shopping","add_label":"Keep","side_by_side":true,"list_first":true}"#,
    );
    wait_for_text(&mut backend, "Shopping");
    assert!(rect(&backend, "notes").x < rect(&backend, "editor").x);
    assert!(backend.capture_frame().plain_text().contains("Keep"));

    save(&path, r#"{"title":"Broken"}"#);
    wait_for_text(&mut backend, "missing field");
    assert!(backend.capture_frame().plain_text().contains("Shopping"));

    // The draft kept its focus, text and caret, and submitting it still reaches the component.
    backend.send_text("oat ").unwrap();
    backend.send_key(key(KeyCode::Enter)).unwrap();
    let list = rect(&backend, "notes");
    let frame = backend.capture_frame().plain_text();
    let first_note: String = frame
        .lines()
        .nth(list.y as usize)
        .unwrap()
        .chars()
        .skip(list.x as usize)
        .take(list.w as usize)
        .collect();
    assert!(first_note.contains("buy oat milk"), "{frame}");
}

#[test]
fn changes_older_than_a_load_or_from_a_replaced_file_are_ignored() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("number");
    save(&path, "1");
    let mut backend = TestBackend::new(Numbers::new(&path));

    save(&path, "2");
    wait_for(&mut backend, "a queued change", |state| {
        state.held.len() == 1
    });
    save(&path, "3");
    let state = backend.state_mut();
    state.files[0].load();
    let stale = state.held.remove(0);
    assert!(!state.files[0].apply(stale.clone()));
    assert_eq!(*state.files[0].value(), 3);

    let mut replacement = WatchedFile::new(&path, 7, parse_number);
    assert!(!replacement.apply(stale));
    assert_eq!(*replacement.value(), 7);
}

#[test]
fn restoring_the_file_after_a_failed_manual_load_clears_the_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("number");
    save(&path, "1");
    let mut backend = TestBackend::new(Numbers::new(&path));
    save(&path, "2");
    wait_for(&mut backend, "the watcher", |state| !state.held.is_empty());

    save(&path, "x");
    backend.state_mut().files[0].load();
    assert!(backend.state().files[0].error().is_some());
    // The watcher last reported these contents, but the component has since moved on.
    save(&path, "2");
    let deadline = Instant::now() + TIMEOUT;
    while backend.state().files[0].error().is_some() {
        assert!(Instant::now() < deadline, "the error was never cleared");
        std::thread::sleep(Duration::from_millis(1));
        backend.pump().unwrap();
        let state = backend.state_mut();
        for change in std::mem::take(&mut state.held) {
            state.files[0].apply(change);
        }
    }
    assert_eq!(*backend.state().files[0].value(), 2);
}

#[test]
fn dropping_the_file_stops_its_idle_watcher() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("number");
    save(&path, "1");
    let mut backend = TestBackend::new(Numbers::new(&path));
    save(&path, "2");
    wait_for(&mut backend, "the watcher", |state| !state.held.is_empty());

    let in_use = Arc::clone(&backend.component().in_use);
    backend.state_mut().files.clear();
    let deadline = Instant::now() + TIMEOUT;
    // The component and this test hold the remaining two references.
    while Arc::strong_count(&in_use) > 2 {
        assert!(
            Instant::now() < deadline,
            "the watching thread is still running"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn watching_leaves_command_workers_free_and_automation_idle() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("number");
    save(&path, "1");
    // More watches than the command pool has workers, so holding one per watch would block it.
    let numbers = Numbers {
        watches: 12,
        ..Numbers::new(&path)
    };
    let mut session = AutomationSession::new(numbers, AutomationOptions::default()).unwrap();
    session
        .wait_for_idle(TIMEOUT, Duration::from_millis(20))
        .unwrap();
    session
        .execute(AutomationStep::key(key(KeyCode::Char('p'))))
        .unwrap();
    session
        .wait_for(
            WaitCondition::Exists(Selector::text_contains("pong")),
            TIMEOUT,
        )
        .unwrap();
}

#[test]
fn recreating_every_directory_above_the_file_is_seen() {
    let dir = tempfile::tempdir().unwrap();
    let outer = dir.path().join("outer");
    let inner = outer.join("inner");
    fs::create_dir_all(&inner).unwrap();
    let path = inner.join("number");
    save(&path, "1");
    let mut backend = TestBackend::new(Numbers::new(&path));
    save(&path, "2");
    wait_for(&mut backend, "the watcher", |state| state.held.len() == 1);

    fs::remove_dir_all(&outer).unwrap();
    wait_for(&mut backend, "the missing file", |state| {
        state.held.len() == 2
    });
    fs::create_dir_all(&inner).unwrap();
    save(&path, "3");
    wait_for(&mut backend, "the new file", |state| state.held.len() == 3);
    let state = backend.state_mut();
    assert!(state.files[0].apply(state.held.pop().unwrap()));
    assert_eq!(*state.files[0].value(), 3);
}

#[cfg(unix)]
#[test]
fn edits_behind_a_symlink_and_symlink_swaps_are_seen() {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("store");
    let config = dir.path().join("config");
    fs::create_dir(&store).unwrap();
    fs::create_dir(&config).unwrap();
    save(&store.join("a"), "1");
    save(&store.join("b"), "10");
    let path = config.join("number");
    std::os::unix::fs::symlink(store.join("a"), &path).unwrap();
    let mut backend = TestBackend::new(Numbers::new(&path));

    let mut expect = |expected: u32| {
        let deadline = Instant::now() + TIMEOUT;
        while *backend.state().files[0].value() != expected {
            assert!(Instant::now() < deadline, "never saw {expected}");
            std::thread::sleep(Duration::from_millis(1));
            backend.pump().unwrap();
            let state = backend.state_mut();
            for change in std::mem::take(&mut state.held) {
                state.files[0].apply(change);
            }
        }
    };
    save(&store.join("a"), "2");
    expect(2);
    let swapped = config.join("swapped");
    std::os::unix::fs::symlink(store.join("b"), &swapped).unwrap();
    fs::rename(&swapped, &path).unwrap();
    expect(10);
    save(&store.join("b"), "11");
    expect(11);
}
