//! Run with `cargo run --example keyboard_workspace`.
//! Move a panel, undo through a toast, then record a shortcut in a root modal.
use tui_lipan::prelude::*;
use tui_lipan::{DragOverEvent, DragSlotAxis, DropInsertion, OverlayId};

struct Workspace;
type Panel = &'static str;

struct State {
    panels: Vec<Panel>,
    destination: Option<(Panel, DropInsertion)>,
    undo: Option<(Vec<Panel>, OverlayId)>,
    recording: bool,
    recorded: Option<String>,
}

enum Msg {
    Preview(Panel, DropInsertion),
    Leave,
    Move(Panel, Panel, DropInsertion),
    Undo,
    Record,
    Finish(Option<KeyBinding>),
}

impl Component for Workspace {
    type Properties = ();
    type State = State;
    type Message = Msg;

    fn create_state(&self, _: &()) -> State {
        State {
            panels: vec!["Files", "Outline", "Search", "History"],
            destination: None,
            undo: None,
            recording: false,
            recorded: None,
        }
    }

    fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
        match msg {
            Msg::Preview(panel, side) => ctx.state.destination = Some((panel, side)),
            Msg::Leave => ctx.state.destination = None,
            Msg::Move(panel, target, side) => {
                let panels = &ctx.state.panels;
                let (Some(from), Some(to)) = (
                    panels.iter().position(|p| *p == panel),
                    panels.iter().position(|p| *p == target),
                ) else {
                    return Update::none();
                };
                let slot = side.move_index(from, to);
                if slot == from {
                    return Update::none();
                }
                if let Some((_, id)) = ctx.state.undo.take() {
                    ctx.toast().dismiss_immediately(id);
                }
                let before = panels.clone();
                ctx.state.panels.remove(from);
                ctx.state.panels.insert(slot, panel);
                let id = ctx.toast().push(
                    Toast::new(format!("Moved {panel}  ·  U to undo"))
                        .duration(6.0)
                        .on_click(ctx.link().callback(|_| Msg::Undo)),
                );
                ctx.state.undo = Some((before, id));
                ctx.request_focus(panel);
            }
            Msg::Undo => {
                if let Some((before, id)) = ctx.state.undo.take() {
                    ctx.toast().dismiss(id);
                    ctx.state.panels = before;
                }
            }
            Msg::Record => ctx.state.recording = true,
            Msg::Finish(binding) => {
                if let Some(binding) = binding {
                    ctx.state.recorded = Some(binding.label());
                }
                ctx.state.recording = false;
            }
        }
        Update::render()
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        if key.is(KeyCode::Char('u')) && !ctx.state.recording && ctx.toast().activate_latest() {
            return KeyUpdate::handled(Update::render());
        }
        if key.is(KeyCode::Char('q')) {
            ctx.quit();
            return KeyUpdate::handled(Update::none());
        }
        KeyUpdate::unhandled(Update::none())
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let panels = VStack::new()
            .gap(1)
            .children(ctx.state.panels.iter().map(|&name| {
                let source = DragSource::new()
                    .focusable(true)
                    .drag_group("panel")
                    .on_drag_start(move |_| Some(Box::new(name)))
                    .child(Text::new(name).width(Length::Flex(1)).height(Length::Px(1)))
                    .key(name)
                    .automation_id(name)
                    .semantic_name(name);
                DropTarget::new()
                    .accept_group("panel")
                    .on_drag_over(ctx.link().callback(move |e: DragOverEvent| {
                        Msg::Preview(name, e.insertion(DragSlotAxis::Vertical))
                    }))
                    .on_drag_leave(ctx.link().callback(|_| Msg::Leave))
                    .on_drop(ctx.link().callback(move |e: DropEvent| {
                        let Some(&panel) = e.payload.downcast_ref::<Panel>() else {
                            return Msg::Leave;
                        };
                        Msg::Move(panel, name, e.insertion(DragSlotAxis::Vertical))
                    }))
                    .child(source)
                    .key(format!("slot-{name}"))
                    .semantic_name(format!("{name} position"))
            }));
        let hint = match ctx.state.destination {
            Some((name, DropInsertion::Before)) => format!("Insert before {name}"),
            Some((name, DropInsertion::After)) => format!("Insert after {name}"),
            None => "Tab to a panel".into(),
        };
        let instructions = "Space pick/drop · ↑↓ move\nHome before · End after\nEsc cancel";
        let details = VStack::new()
            .gap(1)
            .child(Text::new(hint).style(Style::new().bold()))
            .child(Text::new(instructions).overflow(Overflow::Wrap))
            .child(
                Hyperlink::new("Record a shortcut")
                    .focusable(true)
                    .on_activate(ctx.link().callback(|_| Msg::Record))
                    .key("record")
                    .automation_id("record"),
            )
            .child(Text::new(format!(
                "Last key   {}",
                ctx.state.recorded.as_deref().unwrap_or("—")
            )))
            .child(
                Hyperlink::new("Undo last move")
                    .disabled(ctx.state.undo.is_none())
                    .focusable(true)
                    .on_activate(ctx.link().callback(|_| Msg::Undo))
                    .key("undo"),
            );
        let split = Splitter::vertical()
            .focusable(true)
            .weights(vec![1., 2.])
            .min_size(12)
            .child(Frame::new().title("Panels").padding(1).child(panels))
            .child(Frame::new().title("Keyboard").padding(1).child(details))
            .key("split")
            .semantic_name("Panel width");
        let mut root = ZStack::new().child(VStack::new().child(split).child(
            Text::new("Tab focus · ←/→ resize · Home reset · Q quit").overflow(Overflow::Wrap),
        ));
        if ctx.state.recording {
            let capture = KeyCapture::new()
                .on_key(ctx.link().key_handler(|key| {
                    (!key.is(KeyCode::Esc))
                        .then(|| Msg::Finish(Some(KeyBinding::from_key_event(key))))
                }))
                .key("capture")
                .semantic_name("Recording shortcut");
            root = root.child(
                Modal::new()
                    .title("Recording shortcut")
                    .width(Length::Px(44))
                    .dismiss_on_click_outside(false)
                    .on_close(ctx.link().callback(|_| Msg::Finish(None)))
                    .child(
                        VStack::new()
                            .child(
                                Text::new("Press a key to record it. Esc cancels.")
                                    .overflow(Overflow::Wrap),
                            )
                            .child(capture),
                    ),
            );
        }
        root.into()
    }
}

fn main() -> Result<()> {
    App::new()
        .title("Keyboard workspace")
        .mount(Workspace)
        .run()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tui_lipan::TestBackend;

    #[test]
    fn compact_view_keeps_placement_and_cancel_keys_visible() {
        let mut app = TestBackend::new_with_viewport(
            Workspace,
            Rect {
                x: 0,
                y: 0,
                w: 48,
                h: 16,
            },
        );
        app.render();
        let text = app.capture_frame().plain_text();
        for hint in [
            "Home before",
            "End after",
            "Esc cancel",
            "Undo last move",
            "Q quit",
        ] {
            assert!(text.contains(hint), "missing {hint} in {text}");
        }
    }

    #[test]
    fn reorder_undo_and_record_or_escape_restore_focus() {
        let mut app = TestBackend::new(Workspace);
        app.render();
        let press = |app: &mut TestBackend<Workspace>, code| {
            assert!(
                app.send_key(KeyEvent::new(code, KeyMods::NONE)).unwrap(),
                "{code:?}"
            );
        };
        press(&mut app, KeyCode::Tab);
        assert!(app.has_focus_within_key("split"));
        press(&mut app, KeyCode::Right);
        press(&mut app, KeyCode::Home);
        press(&mut app, KeyCode::Tab);
        assert!(app.has_focus_within_key("Files"));
        for code in [
            KeyCode::Char(' '),
            KeyCode::Down,
            KeyCode::End,
            KeyCode::Enter,
        ] {
            press(&mut app, code);
        }
        assert_eq!(
            app.state().panels,
            ["Outline", "Files", "Search", "History"]
        );
        assert!(app.has_focus_within_key("Files"));
        press(&mut app, KeyCode::Char('u'));
        assert_eq!(
            app.state().panels,
            ["Files", "Outline", "Search", "History"]
        );
        assert!(app.has_focus_within_key("Files"));
        for panel in ["Outline", "Search", "History", "record"] {
            press(&mut app, KeyCode::Tab);
            assert!(app.has_focus_within_key(panel), "expected focus on {panel}");
        }
        for code in [KeyCode::Tab, KeyCode::Esc] {
            press(&mut app, KeyCode::Enter);
            assert!(app.has_focus_within_key("capture"));
            assert!(app.capture_frame().plain_text().contains("Esc cancels"));
            press(&mut app, code);
            assert_eq!(app.state().recorded.as_deref(), Some("Tab"));
            assert!(app.has_focus_within_key("record"));
        }
    }
}
