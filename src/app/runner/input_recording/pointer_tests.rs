use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use super::Recording;
use crate::app::runner::{DirtyTracker, RunnerEvent, input_queue::tests::queue};
use crate::clipboard::{ClipboardError, ClipboardProvider, PasteSource, RightClickAction};
use crate::core::event::MouseButton::{Middle, Right};
use crate::host::{HostEvent, HostPointer, HostPointerKind};
use crate::prelude::*;
use serde_json::{Value, json};

struct Clipboard;

impl ClipboardProvider for Clipboard {
    fn read_clipboard_text(&mut self) -> std::result::Result<String, ClipboardError> {
        Ok("clipboard".into())
    }

    fn write_clipboard_text(&mut self, _: &str) -> std::result::Result<(), ClipboardError> {
        Ok(())
    }

    fn read_primary_selection_text(&mut self) -> std::result::Result<String, ClipboardError> {
        Ok("selection".into())
    }

    fn supports_primary_selection(&self) -> bool {
        true
    }
}

struct Targets(Rc<RefCell<Vec<String>>>);

impl Component for Targets {
    type Properties = ();
    type Message = ();
    type State = ();

    fn create_state(&self, _: &()) {}

    fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _: &Context<Self>) -> Element {
        let paste = self.0.clone();
        let close = self.0.clone();
        let menu = self.0.clone();
        VStack::new()
            .child(
                Input::new("")
                    .border(false)
                    .on_change(Callback::new(move |ev: InputEvent| {
                        paste.borrow_mut().push(ev.value.to_string());
                    }))
                    .key("edit"),
            )
            .child(
                DraggableTabBar::new()
                    .tabs([DraggableTab::new("one").closeable(true)])
                    .on_close(Callback::new(move |_| {
                        close.borrow_mut().push("close".into())
                    }))
                    .key("tabs"),
            )
            .child(
                Input::new("")
                    .border(false)
                    .on_context_menu(Callback::new(move |_| {
                        menu.borrow_mut().push("menu".into())
                    }))
                    .key("menu"),
            )
            .into()
    }
}

#[test]
fn pointer_pastes_are_redacted_but_tab_close_and_context_menu_replay() {
    use HostPointerKind::{Down, ScrollDown, Up};

    let app = App::new()
        .clipboard_provider(Clipboard)
        .clipboard_config(ClipboardConfig {
            enable_primary_selection: true,
            middle_click_paste: PasteSource::PrimarySelection,
            right_click_action: RightClickAction::PasteClipboard,
            ..ClipboardConfig::default()
        });
    let calls = Rc::new(RefCell::new(Vec::new()));
    let mut backend = crate::TestBackend::new_with_app(app, Targets(calls.clone()), ());
    let row = |key: &'static str| backend.rect_of_key(&Key::from(key)).unwrap().y as u16;
    let (edit, tabs, menu) = (row("edit"), row("tabs"), row("menu"));
    let pointer = |kind, y| HostEvent::Pointer(HostPointer::new(kind, 1, y));
    let mut input = queue([
        // The first paste press is consumed by the scroll burst.
        pointer(ScrollDown, edit),
        pointer(Down(Middle), edit),
        pointer(Up(Middle), edit),
        pointer(Down(Middle), tabs),
        pointer(Up(Middle), tabs),
        pointer(Down(Right), edit),
        pointer(Up(Right), edit),
        pointer(Down(Right), menu),
        pointer(Up(Right), menu),
    ]);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("clicks.json");
    input.recording = Some(Box::new(Recording::create(&path, 80, 24).unwrap()));
    while let Some(RunnerEvent::Host(HostEvent::Pointer(event))) =
        input.wait(Duration::ZERO).unwrap()
    {
        let recording = input.recording.as_mut().unwrap();
        recording.last_action = std::time::Instant::now();
        recording.observe(&HostEvent::Pointer(event), &backend.runner);
        backend
            .runner
            .handle_pointer(event, &mut input, &mut DirtyTracker::default())
            .unwrap();
    }
    input.recording.take().unwrap().finish().unwrap();
    assert_eq!(
        &*calls.borrow(),
        &["selection", "close", "clipboard", "menu"]
    );
    let doc: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(
        doc["steps"],
        json!([
            {"act": format!("scroll:cell:1,{edit},down")},
            {"redacted": true},
            {"act": format!("mclick:cell:1,{tabs}")},
            {"redacted": true},
            {"act": format!("rclick:cell:1,{menu}")},
        ])
    );
}
