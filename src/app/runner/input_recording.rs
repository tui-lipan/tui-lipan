//! Native fullscreen input to versioned, replayable scenarios. Observe only consumed events.
//! Check privacy against the focus *before* dispatch, even if the key moves it.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::time::Instant;

use super::{Action, AppRunner, Component};
use crate::core::event::{KeyCode, KeyEvent, KeyEventKind, MouseButton};
use crate::core::node::{NodeId, NodeKind, NodeTree};
use crate::host::{HostEvent, HostPointer, HostPointerKind, HostSize};
use crate::input::KeyBinding;

const ENV: &str = "TUI_LIPAN_RECORD_INPUT";
const MAX_STEPS: usize = 4096;

#[derive(serde::Serialize)]
struct Scenario {
    version: u8,
    viewport: String,
    steps: Vec<Step>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    truncated: bool,
}

#[derive(serde::Serialize)]
#[serde(untagged)]
enum Step {
    Action { act: String },
    Redacted { redacted: bool },
}

pub(super) struct Recording {
    file: File,
    scenario: Scenario,
    before_event: Option<usize>,
    last_action: Instant,
    down: Option<(MouseButton, u16, u16)>,
}

impl Recording {
    pub(super) fn from_env(width: u16, height: u16, inline: bool) -> io::Result<Option<Box<Self>>> {
        let Some(path) = std::env::var_os(ENV) else {
            return Ok(None);
        };
        if inline {
            return Err(io::Error::other(
                "input recording requires a fullscreen app",
            ));
        }
        Self::create(Path::new(&path), width, height)
            .map(|recording| Some(Box::new(recording)))
            .map_err(|error| {
                io::Error::new(error.kind(), format!("cannot create {ENV} file: {error}"))
            })
    }

    fn create(path: &Path, width: u16, height: u16) -> io::Result<Self> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        Ok(Self {
            file: options.open(path)?,
            scenario: Scenario {
                version: 1,
                viewport: format!("{width}x{height}"),
                steps: Vec::new(),
                truncated: false,
            },
            before_event: None,
            last_action: Instant::now(),
            down: None,
        })
    }

    pub(super) fn observe<C: Component>(&mut self, event: &HostEvent, runner: &AppRunner<C>) {
        self.before_event = (!self.scenario.truncated).then_some(self.scenario.steps.len());
        if self.scenario.truncated {
            return;
        }
        match event {
            HostEvent::Key(key) if key.is_dispatched() => {
                if private_focus(&runner.core.tree, runner.focus.focused)
                    || matches!(
                        runner.keymap.resolve_action(*key),
                        Action::Paste | Action::PasteImage | Action::PasteFromSelection
                    )
                {
                    return self.redact();
                }
                match key_action(*key) {
                    Some(action) => self.action(action),
                    None => self.redact(),
                }
            }
            // Committed IME text and paste bypass shortcuts. Replaying them as a
            // series of key presses could instead run a command.
            HostEvent::Paste(_) | HostEvent::Text(_) => self.redact(),
            HostEvent::Key(key) if key.code == KeyCode::Unidentified && !key.text.is_empty() => {
                self.redact()
            }
            HostEvent::Pointer(pointer) => self.pointer(*pointer),
            _ => (),
        }
    }

    pub(super) fn resize(&mut self, size: HostSize) {
        self.action(format!("resize:{}x{}", size.columns, size.rows))
    }

    pub(super) fn pointer(&mut self, pointer: HostPointer) {
        use HostPointerKind::*;
        if self.scenario.truncated {
            return;
        }
        let (x, y) = (pointer.column, pointer.row);
        if !pointer.modifiers.is_empty() && !matches!(pointer.kind, Moved) {
            self.down = None;
            return self.redact();
        }
        match pointer.kind {
            Down(button) => {
                self.down = Some((button, x, y));
            }
            Up(button) => {
                let Some((held, from_x, from_y)) = self.down.take() else {
                    return;
                };
                if button != held {
                    return self.redact();
                }
                if (from_x, from_y) != (x, y) {
                    return if button == MouseButton::Left {
                        self.action(format!("drag:cell:{from_x},{from_y}>cell:{x},{y}"))
                    } else {
                        self.redact()
                    };
                }
                let verb = match button {
                    MouseButton::Left => "click",
                    MouseButton::Middle => "mclick",
                    MouseButton::Right => "rclick",
                    // Action scripts have no verb for the side buttons.
                    _ => return self.redact(),
                };
                self.action(format!("{verb}:cell:{x},{y}"))
            }
            Drag(_) => (),
            Moved => {
                // Preserve hovered destinations without spending a step per pixel.
                if self.last_action.elapsed().as_millis() < 200
                    && let Some(Step::Action { act }) = self.scenario.steps.last_mut()
                    && act.starts_with("hover:")
                {
                    *act = format!("hover:cell:{x},{y}");
                    return;
                }
                self.action(format!("hover:cell:{x},{y}"))
            }
            ScrollUp => self.action(format!("scroll:cell:{x},{y},up")),
            ScrollDown => self.action(format!("scroll:cell:{x},{y},down")),
            ScrollLeft | ScrollRight => self.redact(),
        }
    }

    pub(super) fn redact_pointer_paste(&mut self) {
        self.down = None;
        self.redact();
    }

    fn action(&mut self, act: String) {
        let now = Instant::now();
        let elapsed = now.duration_since(self.last_action).as_millis();
        self.last_action = now;
        if elapsed >= 200 {
            // Never end a partial recording with a wait for a missing action.
            if self.scenario.steps.len() + 2 > MAX_STEPS {
                self.scenario.truncated = true;
                return;
            }
            self.push(Step::Action {
                act: format!("wait:{}", elapsed.min(2000)),
            });
        }
        self.push(Step::Action { act })
    }

    fn redact(&mut self) {
        self.last_action = Instant::now();
        // Keep neither the length nor the rhythm of a run of sensitive input.
        if !matches!(self.scenario.steps.last(), Some(Step::Redacted { .. })) {
            self.push(Step::Redacted { redacted: true });
        }
    }

    fn push(&mut self, step: Step) {
        if self.scenario.steps.len() >= MAX_STEPS {
            self.scenario.truncated = true;
        } else if !self.scenario.truncated {
            self.scenario.steps.push(step);
        }
    }

    // Leave the replay session alive and inspectable at the last screen.
    pub(super) fn omit_exit(&mut self) {
        // An exit key beyond the limit is omitted too. Keep any earlier overflow.
        if let Some(len) = self.before_event {
            self.scenario.steps.truncate(len);
            self.scenario.truncated = false;
        }
    }

    pub(super) fn finish(mut self) -> io::Result<()> {
        // Each action comes from a single key, a cell gesture or a bounded
        // duration. No variable-sized host payload enters the file.
        let mut bytes = serde_json::to_vec_pretty(&self.scenario)?;
        bytes.push(b'\n');
        self.file.write_all(&bytes)
    }
}

fn private_focus(tree: &NodeTree, mut focus: Option<NodeId>) -> bool {
    while let Some(id) = focus {
        if !tree.is_valid(id) {
            return true;
        }
        let node = tree.node(id);
        if node.semantic_value_sensitive || node.semantic_hidden {
            return true;
        }
        match &node.kind {
            NodeKind::Input(input) if input.mask.is_some() => return true,
            #[cfg(feature = "terminal")]
            NodeKind::Terminal(_) => return true,
            _ => {}
        }
        focus = node.parent;
    }
    false
}

fn key_action(key: KeyEvent) -> Option<String> {
    let repeat = key.kind == KeyEventKind::Repeat;
    if let KeyCode::Char(ch) = key.code
        && key.mods.is_empty()
        && ch != ';'
        && !ch.is_whitespace()
        && !ch.is_control()
    {
        // Binding identities fold ASCII case. Keep the actual typed character.
        let verb = if repeat { "repeat" } else { "type" };
        return Some(format!("{verb}:{ch}"));
    }
    let source = KeyBinding::from_key_event(key).to_source();
    let source = source.replace(';', "semicolon");
    if source.chars().any(char::is_control) {
        return None;
    }
    let verb = if repeat { "repeat" } else { "key" };
    let act = format!("{verb}:{source}");
    crate::ui_snapshot::compile_script(&act).ok()?;
    Some(act)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::runner::input_queue::tests::queue;
    use crate::core::event::KeyMods;
    use crate::prelude::*;
    use serde_json::{Value, json};
    use std::fs;

    struct Fields;

    impl Component for Fields {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _: &()) {}

        fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn view(&self, _: &Context<Self>) -> Element {
            let field = || Input::new("").on_change(Callback::new(|_| {}));
            VStack::new()
                .child(field())
                .child(field().mask(Some('*')))
                .child(VStack::new().child(field()).sensitive_value(true))
                .into()
        }
    }

    fn key(code: KeyCode) -> HostEvent {
        HostEvent::Key(KeyEvent::new(code, KeyMods::NONE))
    }

    #[test]
    fn protected_input_is_a_single_marker_and_never_appears_in_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("input.json");
        let mut recording = Recording::create(&path, 80, 24).unwrap();
        assert_eq!(
            Recording::create(&path, 80, 24).err().unwrap().kind(),
            io::ErrorKind::AlreadyExists
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o077, 0);
        }

        let mut runner = AppRunner::new(App::new(), Fields, ());
        runner.mount(Rect {
            w: 80,
            h: 24,
            ..Rect::default()
        });
        let ids = runner.core.tree.focusables();
        assert_eq!(ids.len(), 3);
        for id in &ids[1..] {
            runner.set_focus(*id);
            for ch in "private".chars() {
                recording.observe(&key(KeyCode::Char(ch)), &runner);
            }
            runner.set_focus(ids[0]);
            recording.last_action = Instant::now();
            recording.observe(&key(KeyCode::Tab), &runner);
        }
        recording.observe(&HostEvent::Paste("password; click:3,4".into()), &runner);
        recording.observe(
            &HostEvent::Key(KeyEvent::new(KeyCode::Char('v'), KeyMods::CTRL)),
            &runner,
        );
        recording.observe(&key(KeyCode::Esc), &runner);
        recording.omit_exit();
        recording.finish().unwrap();
        let value: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(
            value,
            json!({"version":1,"viewport":"80x24","steps":[
                {"redacted":true},{"act":"key:tab"},
                {"redacted":true},{"act":"key:tab"},
                {"redacted":true}
            ]})
        );
    }

    #[test]
    fn step_limit_preserves_the_recording_and_only_flags_dropped_input() {
        let dir = tempfile::tempdir().unwrap();
        let runner = AppRunner::new(App::new(), Fields, ());
        for overflow in [false, true] {
            let path = dir.path().join(format!("{overflow}.json"));
            let mut recording = Recording::create(&path, 80, 24).unwrap();
            for _ in 0..MAX_STEPS {
                recording.last_action = Instant::now();
                recording.pointer(HostPointer::new(HostPointerKind::ScrollDown, 1, 2));
            }
            if overflow {
                recording.observe(&key(KeyCode::Tab), &runner);
            }
            recording.observe(&key(KeyCode::Esc), &runner);
            recording.omit_exit();
            recording.finish().unwrap();
            let doc: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
            assert_eq!(doc["steps"].as_array().unwrap().len(), MAX_STEPS);
            assert_eq!(doc["steps"][MAX_STEPS - 1]["act"], "scroll:cell:1,2,down");
            assert_eq!(doc.get("truncated"), overflow.then_some(&Value::Bool(true)));
        }
    }

    #[test]
    fn replay_keeps_a_held_shortcut_from_running_twice() {
        use std::{cell::Cell, rc::Rc};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("held.json");
        let mut recording = Recording::create(&path, 80, 24).unwrap();
        let mut backend = crate::TestBackend::new(Fields);
        let runs = Rc::new(Cell::new(0));
        let counter = runs.clone();
        backend.runner.core.ctx.command_registry().register(
            crate::CommandEntry::builder("once")
                .shortcut("ctrl-g".parse().unwrap())
                .repeatable(false)
                .handler(Callback::new(move |_| counter.set(counter.get() + 1)))
                .build(),
        );
        let press = KeyEvent::new(KeyCode::Char('g'), KeyMods::CTRL);
        for event in [press, press.with_kind(KeyEventKind::Repeat)] {
            recording.observe(&HostEvent::Key(event), &backend.runner);
        }
        recording.finish().unwrap();
        let doc: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        for action in doc["steps"].as_array().unwrap() {
            for step in crate::ui_snapshot::compile_script(action["act"].as_str().unwrap()).unwrap()
            {
                crate::session::execute_operation(&mut backend, &step.kind).unwrap();
            }
        }
        assert_eq!(runs.get(), 1);
    }

    #[test]
    fn recorded_actions_survive_script_parsing_and_queue_bursts() {
        use HostPointerKind::*;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("input.json");
        let mut recording = Recording::create(&path, 80, 24).unwrap();
        let runner = AppRunner::new(App::new(), Fields, ());
        for ch in "Aą; ,".chars() {
            recording.observe(&key(KeyCode::Char(ch)), &runner);
        }
        recording.pointer(HostPointer::new(Down(MouseButton::Left), 1, 2));
        let mut q = queue([
            HostEvent::Pointer(HostPointer::new(Drag(MouseButton::Left), 5, 6)),
            HostEvent::Pointer(HostPointer::new(Up(MouseButton::Left), 5, 6)),
            HostEvent::Pointer(HostPointer::new(ScrollDown, 5, 6)),
            HostEvent::Resize(HostSize::new(110, 30)),
        ]);
        q.recording = Some(Box::new(recording));
        while q.next_pointer().unwrap().is_some() {}
        q.last_resize(HostSize::new(100, 25)).unwrap();
        q.recording.take().unwrap().finish().unwrap();
        let value: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        let actions = value["steps"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["act"].as_str().unwrap())
            .filter(|act| !act.starts_with("wait:"))
            .collect::<Vec<_>>();
        let mut session =
            crate::AutomationSession::new(Fields, crate::AutomationOptions::default()).unwrap();
        session.execute_script(&actions.join("; ")).unwrap();
        assert_eq!(
            actions,
            [
                "type:A",
                "type:ą",
                "key:semicolon",
                "key:space",
                "type:,",
                "drag:cell:1,2>cell:5,6",
                "scroll:cell:5,6,down",
                "resize:110x30"
            ]
        );
    }
}

#[cfg(test)]
mod pointer_tests;
