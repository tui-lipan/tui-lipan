use super::*;
use crate::core::event::{MouseButton, MouseKind};
use crate::prelude::*;
use crate::session::OperationHost;
use crate::{
    HexAreaChangeEvent, HexAreaCursorEvent, HexAreaDeltaEvent, HexAreaEditKind, SemanticRole,
    TestBackend,
};

struct Binary {
    len: usize,
    contiguous: bool,
}

struct State {
    buffer: HexBuffer,
    cursor: usize,
    anchor: Option<usize>,
    last_edit: Option<HexAreaEditEvent>,
    budget: usize,
    read_only: bool,
    offset: Option<usize>,
}

enum Message {
    Move(HexAreaCursorEvent),
    Scroll(ScrollEvent),
    Delta(HexAreaDeltaEvent),
    Snapshot(HexAreaChangeEvent),
}

impl Component for Binary {
    type State = State;
    type Properties = ();
    type Message = Message;

    fn create_state(&self, _: &()) -> State {
        State {
            buffer: HexBuffer::new(vec![0x41; self.len]),
            cursor: 0,
            anchor: Some(1),
            last_edit: None,
            budget: 64 * 1024,
            read_only: false,
            offset: None,
        }
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let state = &ctx.state;
        let area = HexArea::default()
            .buffer(state.buffer.clone())
            .read_only(state.read_only)
            .cursor(state.cursor)
            .anchor(state.anchor)
            .history_bytes(state.budget)
            .scroll_offset(state.offset)
            .on_cursor_change(ctx.link().callback(Message::Move));
        let area = if state.offset.is_some() {
            area.on_scroll(ctx.link().callback(Message::Scroll))
        } else {
            area
        };
        if self.contiguous {
            area.on_change(ctx.link().callback(Message::Snapshot))
        } else {
            area.on_delta(ctx.link().callback(Message::Delta))
        }
        .key("bytes")
    }

    fn update(&mut self, message: Message, ctx: &mut Context<Self>) -> Update {
        let state = &mut ctx.state;
        (state.cursor, state.anchor) = match message {
            Message::Delta(event) => {
                state.last_edit = Some(event.edit);
                state.buffer = event.buffer;
                (event.cursor, event.anchor)
            }
            Message::Snapshot(event) => {
                state.buffer = HexBuffer::new(event.bytes);
                (event.cursor, event.anchor)
            }
            Message::Move(event) => (event.cursor, event.anchor),
            Message::Scroll(event) => {
                state.offset = Some(event.offset);
                return Update::render();
            }
        };
        Update::render()
    }
}

fn mount(len: usize, contiguous: bool) -> TestBackend<Binary> {
    let mut app = TestBackend::new(Binary { len, contiguous });
    app.render();
    app.focus_key(&"bytes".into());
    app
}

fn press(app: &mut TestBackend<Binary>, code: KeyCode, mods: KeyMods) {
    app.send_key(KeyEvent::new(code, mods)).unwrap();
    app.render();
}

fn assert_document(
    app: &TestBackend<Binary>,
    expected: &[u8],
    cursor: usize,
    anchor: Option<usize>,
) {
    let state = app.state();
    assert!(
        state
            .buffer
            .chunks()
            .flatten()
            .copied()
            .eq(expected.iter().copied())
    );
    assert_eq!((state.cursor, state.anchor), (cursor, anchor));
}

#[test]
fn edits_and_replay_restore_bytes_and_selection_on_both_paths() {
    for contiguous in [false, true] {
        let mut app = mount(2, contiguous);
        let semantics = app.semantics();
        let hex = semantics
            .nodes()
            .find(|n| n.role == SemanticRole::HexArea)
            .unwrap();
        assert!(!hex.read_only);
        assert_eq!(
            hex.value.as_ref().unwrap().text.as_deref(),
            Some("2 bytes, offset 0, 2 selected")
        );
        press(&mut app, KeyCode::Char('b'), KeyMods::NONE);
        assert_document(&app, &[0xb0, 0x41], 0, None);
        press(&mut app, KeyCode::Esc, KeyMods::NONE);
        assert_document(&app, b"AA", 0, None);
        press(&mut app, KeyCode::Char('z'), KeyMods::CTRL);
        press(&mut app, KeyCode::Char('z'), KeyMods::CTRL);
        assert_document(&app, b"AA", 0, Some(1));
        press(&mut app, KeyCode::Delete, KeyMods::NONE);
        press(&mut app, KeyCode::Char('y'), KeyMods::CTRL);
        assert_document(&app, b"A", 0, None);
        press(&mut app, KeyCode::Delete, KeyMods::NONE);
        assert_document(&app, b"", 0, None);
        press(&mut app, KeyCode::Insert, KeyMods::NONE);
        assert_document(&app, &[0], 0, None);
        press(&mut app, KeyCode::Char('z'), KeyMods::CTRL);
        assert_document(&app, b"", 0, None);
        if !contiguous {
            let edit = app.state().last_edit.unwrap();
            assert_eq!(
                (edit.kind, edit.before, edit.after),
                (HexAreaEditKind::Delete, Some(0), None)
            );
        }
        press(&mut app, KeyCode::Char('y'), KeyMods::CTRL);
        press(&mut app, KeyCode::Char('4'), KeyMods::NONE);
        press(&mut app, KeyCode::Char('2'), KeyMods::NONE);
        assert_document(&app, b"B", 0, None);
        assert!(app.capture_frame().plain_text().contains("42 "));
        app.state_mut().read_only = true;
        app.render();
        press(&mut app, KeyCode::Delete, KeyMods::NONE);
        assert_document(&app, b"B", 0, None);
        assert!(
            app.semantics()
                .nodes()
                .any(|n| n.role == SemanticRole::HexArea && n.read_only)
        );
    }
}

#[test]
fn structural_edits_cross_pages_without_flattening_or_mutating_prior_versions() {
    let mut app = mount(2 * PAGE + 1, false);
    let initial = app.state().buffer.clone();
    app.state_mut().cursor = PAGE;
    app.render();
    SNAPSHOTS.set(0);
    press(&mut app, KeyCode::Insert, KeyMods::NONE);
    assert_eq!(app.state().buffer.get(PAGE), Some(&0));
    assert_eq!(initial.get(PAGE), Some(&0x41));
    press(&mut app, KeyCode::Backspace, KeyMods::NONE);
    assert_eq!(app.state().buffer.get(PAGE - 1), Some(&0));
    assert_eq!(app.state().buffer.get(PAGE), Some(&0x41));
    press(&mut app, KeyCode::Char('z'), KeyMods::CTRL);
    press(&mut app, KeyCode::Char('z'), KeyMods::CTRL);
    assert_eq!(app.state().buffer, initial);
    assert_eq!(app.state().anchor, Some(1));
    assert_eq!(SNAPSHOTS.get(), 0);
    app.state_mut().budget = 0;
    app.render();
    press(&mut app, KeyCode::Char('e'), KeyMods::NONE);
    press(&mut app, KeyCode::Char('z'), KeyMods::CTRL);
    assert_eq!(app.state().buffer.get(PAGE), Some(&0xe0));
    app.state_mut().buffer = HexBuffer::new([1u8, 2]);
    app.state_mut().cursor = 0;
    app.render();
    press(&mut app, KeyCode::Char('3'), KeyMods::NONE);
    assert_document(&app, &[0x30, 2], 0, None);
}

#[test]
fn deleting_the_last_row_and_undoing_it_moves_the_controlled_viewport() {
    let mut app = mount(17, false);
    app.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 80,
        h: 1,
    });
    app.state_mut().offset = Some(1);
    app.state_mut().cursor = 16;
    app.render();
    press(&mut app, KeyCode::Delete, KeyMods::NONE);
    assert_eq!(app.state().offset, Some(0));
    assert!(app.capture_frame().plain_text().contains("00000000"));
    press(&mut app, KeyCode::Char('z'), KeyMods::CTRL);
    assert_eq!(app.state().offset, Some(1));
    assert!(app.capture_frame().plain_text().contains("00000010"));
}

#[test]
fn semantic_click_targets_ascii_after_a_delta_and_rejects_gaps() {
    let mut app = mount(16, false);
    press(&mut app, KeyCode::Insert, KeyMods::NONE);
    let click = crate::AutomationStep::click(crate::Selector::role(SemanticRole::HexArea));
    // The ASCII column starts at cell 59. Centre the viewport on byte 1.
    app.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 120,
        h: 1,
    });
    app.render();
    crate::session::execute_operation(&mut app, &click.kind).unwrap();
    assert_eq!(app.state().cursor, 1);
    // Cell 12 is the gap between the first two hex bytes.
    app.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 24,
        h: 1,
    });
    app.render();
    assert!(matches!(
        crate::session::execute_operation(&mut app, &click.kind),
        Err(crate::AutomationError::NotActionable)
    ));
}

#[test]
fn pointer_click_drag_wheel_and_selection_clear_work_through_dispatch() {
    let mut app = mount(64, false);
    app.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 80,
        h: 2,
    });
    app.state_mut().offset = Some(0);
    app.state_mut().cursor = 0;
    app.state_mut().anchor = None;
    app.render();

    // Hex column starts at x = 10 ("00000000: "); byte i starts at 10 + i * 3.
    let mouse = |x, y, kind| MouseEvent {
        x,
        y,
        kind,
        mods: KeyMods::NONE,
    };
    app.send_mouse(mouse(13, 0, MouseKind::Moved)).unwrap();
    app.send_mouse(mouse(13, 0, MouseKind::Down(MouseButton::Left)))
        .unwrap();
    app.render();
    assert_eq!((app.state().cursor, app.state().anchor), (1, None));

    app.send_mouse(mouse(19, 0, MouseKind::Drag(MouseButton::Left)))
        .unwrap();
    app.render();
    assert_eq!((app.state().cursor, app.state().anchor), (3, Some(1)));

    app.send_mouse(mouse(19, 0, MouseKind::Up(MouseButton::Left)))
        .unwrap();
    app.render();
    assert_eq!((app.state().cursor, app.state().anchor), (3, Some(1)));

    // Clicking outside the HexArea clears the active selection via selection_clear dispatch.
    app.send_mouse(mouse(0, 5, MouseKind::Down(MouseButton::Left)))
        .unwrap();
    app.render();
    assert_eq!((app.state().cursor, app.state().anchor), (3, None));

    // Wheel down scrolls the controlled offset via HexArea scroll dispatch.
    app.send_mouse(mouse(13, 0, MouseKind::ScrollDown)).unwrap();
    app.render();
    assert!(
        app.state().offset.is_some_and(|offset| offset > 0),
        "expected wheel scroll to advance offset, got {:?}",
        app.state().offset
    );
}

fn measure(contiguous: bool) {
    const LEN: usize = 10 * 1024 * 1024;
    let mut app = mount(LEN, contiguous);
    SNAPSHOTS.set(0);
    COPIED_BYTES.set(0);
    let mut elapsed = Vec::new();
    for i in 0..100 {
        let start = std::time::Instant::now();
        press(
            &mut app,
            KeyCode::Char(if i % 2 == 0 { 'b' } else { 'c' }),
            KeyMods::NONE,
        );
        elapsed.push(start.elapsed());
    }
    elapsed.sort();
    let peak = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    eprintln!(
        "contiguous={contiguous} edits=100 copied={} snapshots={} p50={:?} p95={:?} {}",
        COPIED_BYTES.get(),
        SNAPSHOTS.get(),
        elapsed[49],
        elapsed[94],
        peak.lines()
            .find(|line| line.starts_with("VmHWM:"))
            .unwrap_or("RSS unavailable")
    );
    assert_eq!(SNAPSHOTS.get(), if contiguous { 100 } else { 0 });
    assert_eq!(
        COPIED_BYTES.get(),
        100 * if contiguous { LEN } else { PAGE }
    );
    for (key, edited) in [('z', false), ('y', true)] {
        for _ in 0..100 {
            press(&mut app, KeyCode::Char(key), KeyMods::CTRL);
        }
        let state = app.state();
        assert_eq!(
            (state.cursor, state.anchor),
            if edited { (50, None) } else { (0, Some(1)) }
        );
        assert_eq!(state.buffer.len(), LEN);
        assert!(
            state
                .buffer
                .chunks()
                .flatten()
                .enumerate()
                .all(|(i, b)| *b == if edited && i < 50 { 0xbc } else { 0x41 })
        );
    }
}

#[test]
#[ignore = "10 MiB typing and replay probe, run alone for peak RSS"]
fn measure_hex_delta() {
    measure(false);
}

#[test]
#[ignore = "10 MiB typing and replay probe, run alone for peak RSS"]
fn measure_hex_contiguous() {
    measure(true);
}
