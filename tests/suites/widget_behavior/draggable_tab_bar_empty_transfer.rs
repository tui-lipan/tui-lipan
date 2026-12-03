use tui_lipan::core::event::{MouseButton, MouseEvent, MouseKind};
use tui_lipan::prelude::*;
use tui_lipan::{
    DragOverEvent, DragReorderMode, DraggableTabDragEndEvent, DraggableTabDragPayload,
    DraggableTabDragStartEvent, TestBackend,
};

#[derive(Default)]
struct EmptyTransfer {
    body_targets: bool,
    separate_groups: bool,
    source_only_callback: bool,
    disabled_destination: bool,
    layered_body: bool,
    mode: DragReorderMode,
}

#[derive(Default)]
struct State {
    left: Vec<String>,
    right: Vec<String>,
    selected: Option<usize>,
    epoch: usize,
}

#[derive(Clone)]
enum Msg {
    Transfer(Option<usize>, DraggableTabTransferEvent),
    Select(TabsEvent),
}

impl Component for EmptyTransfer {
    type State = State;
    type Message = Msg;
    type Properties = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {
        State {
            left: vec!["Agents".to_string()],
            ..State::default()
        }
    }

    fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
        match msg {
            Msg::Transfer(epoch, event) => {
                if epoch.is_some_and(|epoch| epoch != ctx.state.epoch) {
                    return Update::none();
                }
                let state = &mut ctx.state;
                let (from, to) = if event.from_bar.as_ref() == "top" {
                    (&mut state.left, &mut state.right)
                } else {
                    (&mut state.right, &mut state.left)
                };
                let tab = from.remove(event.from);
                to.insert(event.to, tab);
                state.epoch += 1;
            }
            Msg::Select(event) => ctx.state.selected = Some(event.index),
        }
        Update::full()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let epoch = (!self.source_only_callback).then_some(ctx.state.epoch);
        let bar = |id: &'static str, tabs: &[String]| -> Element {
            let mut bar = DraggableTabBar::new()
                .tabs(tabs.iter().map(|tab| {
                    if tab == "+" {
                        DraggableTab::action(tab.as_str())
                    } else {
                        DraggableTab::new(tab.as_str())
                    }
                }))
                .disabled(self.disabled_destination && id == "bottom")
                .bar_id(id)
                .drag_group(if self.separate_groups && id == "bottom" {
                    "other"
                } else {
                    "sidebar"
                })
                .reorder_mode(self.mode)
                .height(Length::Px(1))
                .on_select(ctx.link().callback(Msg::Select));
            if !self.source_only_callback || id == "top" {
                bar = bar.on_transfer(
                    ctx.link()
                        .callback(move |event| Msg::Transfer(epoch, event)),
                );
            }
            if self.body_targets {
                bar = bar.drop_area(id);
                let body = Text::new("Body").height(Length::Flex(1));
                if self.layered_body {
                    VStack::new()
                        .height(Length::Px(5))
                        .child(
                            ZStack::new()
                                .passthrough(false)
                                .child(VStack::new().child(bar).child(body))
                                .key(id),
                        )
                        .into()
                } else {
                    VStack::new()
                        .height(Length::Px(5))
                        .child(bar)
                        .child(body)
                        .key(id)
                }
            } else {
                bar.into()
            }
        };
        VStack::new()
            .child(bar("top", &ctx.state.left))
            .child(Spacer::new().height(Length::Px(1)))
            .child(bar("bottom", &ctx.state.right))
            .into()
    }
}

fn mouse(x: u16, y: u16, kind: MouseKind) -> MouseEvent {
    MouseEvent {
        x,
        y,
        kind,
        mods: KeyMods::NONE,
    }
}

#[test]
fn live_drag_transfers_into_an_empty_grouped_bar() {
    let mut backend = TestBackend::new(EmptyTransfer::default());
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 3,
    });
    backend.render();

    assert!(
        backend
            .send_mouse(mouse(1, 0, MouseKind::Down(MouseButton::Left)))
            .unwrap()
    );
    assert!(
        backend
            .send_mouse(mouse(2, 2, MouseKind::Drag(MouseButton::Left)))
            .unwrap()
    );

    assert!(
        backend.state().left.is_empty(),
        "{}",
        backend.capture_ui_snapshot().to_markdown()
    );
    assert_eq!(backend.state().right, ["Agents"]);
    assert_eq!(backend.state().selected, Some(0));
}

#[test]
fn continuous_live_transfers_refresh_source_callbacks_after_every_render() {
    let mut b = TestBackend::new(EmptyTransfer::default());
    b.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 3,
    });
    b.state_mut().left = vec!["Agents".into(), "Panes".into(), "Sessions".into()];
    b.render();
    let row = b.capture_frame().to_fixed_grid_lines().remove(0);
    let x = row.find("Panes").unwrap() as u16;
    b.send_mouse(mouse(x, 0, MouseKind::Down(MouseButton::Left)))
        .unwrap();
    for y in [2, 0, 2, 0] {
        b.send_mouse(mouse(2, y, MouseKind::Drag(MouseButton::Left)))
            .unwrap();
        b.render();
        let state = b.state();
        if y == 2 {
            assert_eq!(state.left, ["Agents", "Sessions"]);
            assert_eq!(state.right, ["Panes"]);
        } else {
            assert!(state.left.iter().any(|tab| tab == "Panes"));
            assert!(state.right.is_empty());
        }
    }
    assert_eq!(b.state().epoch, 4);
}

#[test]
fn panel_bodies_accept_transfers_in_both_reorder_modes() {
    for mode in [DragReorderMode::Live, DragReorderMode::OnDrop] {
        let mut b = TestBackend::new(EmptyTransfer {
            body_targets: true,
            mode,
            ..Default::default()
        });
        b.set_viewport(Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 11,
        });
        b.state_mut().right = vec!["Existing".into()];
        b.render();
        b.send_mouse(mouse(1, 0, MouseKind::Down(MouseButton::Left)))
            .unwrap();
        b.send_mouse(mouse(1, 9, MouseKind::Drag(MouseButton::Left)))
            .unwrap();
        if mode == DragReorderMode::OnDrop {
            assert_eq!(b.state().left, ["Agents"]);
        }
        b.send_mouse(mouse(1, 9, MouseKind::Up(MouseButton::Left)))
            .unwrap();
        assert!(b.state().left.is_empty());
        assert_eq!(b.state().right, ["Existing", "Agents"]);
        assert_eq!(b.state().selected, Some(1));
    }
}

#[test]
fn body_transfer_can_return_to_the_now_empty_source_without_releasing() {
    let mut b = TestBackend::new(EmptyTransfer {
        body_targets: true,
        ..Default::default()
    });
    b.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 11,
    });
    b.render();
    b.send_mouse(mouse(1, 0, MouseKind::Down(MouseButton::Left)))
        .unwrap();
    for y in [9, 3, 9, 3] {
        b.send_mouse(mouse(1, y, MouseKind::Drag(MouseButton::Left)))
            .unwrap();
        b.render();
        assert_eq!(b.state().left.is_empty(), y == 9);
        assert_eq!(b.state().right.is_empty(), y == 3);
    }
    assert_eq!(b.state().epoch, 4);
}

#[test]
fn body_targets_preserve_drag_groups_and_returning_home_cancels_on_drop() {
    for separate_groups in [false, true] {
        let mut b = TestBackend::new(EmptyTransfer {
            body_targets: true,
            separate_groups,
            mode: DragReorderMode::OnDrop,
            ..Default::default()
        });
        b.set_viewport(Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 11,
        });
        b.render();
        b.send_mouse(mouse(1, 0, MouseKind::Down(MouseButton::Left)))
            .unwrap();
        b.send_mouse(mouse(1, 9, MouseKind::Drag(MouseButton::Left)))
            .unwrap();
        if !separate_groups {
            b.send_mouse(mouse(1, 3, MouseKind::Drag(MouseButton::Left)))
                .unwrap();
        }
        b.send_mouse(mouse(
            1,
            if separate_groups { 9 } else { 3 },
            MouseKind::Up(MouseButton::Left),
        ))
        .unwrap();
        assert_eq!(b.state().left, ["Agents"]);
        assert!(b.state().right.is_empty());
        assert_eq!(b.state().epoch, 0);
    }
}

#[test]
fn a_destination_without_a_transfer_callback_keeps_the_shared_source_handler() {
    let mut b = TestBackend::new(EmptyTransfer {
        source_only_callback: true,
        ..Default::default()
    });
    b.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 3,
    });
    b.render();
    b.send_mouse(mouse(1, 0, MouseKind::Down(MouseButton::Left)))
        .unwrap();
    for y in [2, 0] {
        b.send_mouse(mouse(2, y, MouseKind::Drag(MouseButton::Left)))
            .unwrap();
        b.render();
    }
    assert_eq!(b.state().left, ["Agents"]);
    assert!(b.state().right.is_empty());
    assert_eq!(b.state().epoch, 2);
}

#[test]
fn disabled_destinations_reject_body_and_bar_transfers() {
    for mode in [DragReorderMode::Live, DragReorderMode::OnDrop] {
        for y in [6, 9] {
            let mut b = TestBackend::new(EmptyTransfer {
                body_targets: true,
                disabled_destination: true,
                mode,
                ..Default::default()
            });
            b.set_viewport(Rect {
                x: 0,
                y: 0,
                w: 40,
                h: 11,
            });
            b.state_mut().right = vec!["Existing".into()];
            b.render();
            b.send_mouse(mouse(1, 0, MouseKind::Down(MouseButton::Left)))
                .unwrap();
            b.send_mouse(mouse(1, y, MouseKind::Drag(MouseButton::Left)))
                .unwrap();
            b.send_mouse(mouse(1, y, MouseKind::Up(MouseButton::Left)))
                .unwrap();
            assert_eq!(b.state().left, ["Agents"]);
            assert_eq!(b.state().right, ["Existing"]);
            assert_eq!(b.state().epoch, 0);
        }
    }
}

#[test]
fn body_append_inserts_before_trailing_actions_including_action_only_bars() {
    for mode in [DragReorderMode::Live, DragReorderMode::OnDrop] {
        for (existing, insertion) in [
            (vec!["Editor".to_string(), "+".to_string()], 1),
            (vec!["+".to_string()], 0),
            (
                vec!["Editor".to_string(), "+".to_string(), "+".to_string()],
                1,
            ),
            (vec!["+".to_string(), "+".to_string()], 0),
        ] {
            let mut b = TestBackend::new(EmptyTransfer {
                body_targets: true,
                mode,
                ..Default::default()
            });
            b.set_viewport(Rect {
                x: 0,
                y: 0,
                w: 40,
                h: 11,
            });
            b.state_mut().right = existing.clone();
            b.render();
            b.send_mouse(mouse(1, 0, MouseKind::Down(MouseButton::Left)))
                .unwrap();
            b.send_mouse(mouse(1, 9, MouseKind::Drag(MouseButton::Left)))
                .unwrap();
            b.send_mouse(mouse(1, 9, MouseKind::Up(MouseButton::Left)))
                .unwrap();
            let mut expected = existing;
            expected.insert(insertion, "Agents".into());
            assert!(b.state().left.is_empty());
            assert_eq!(b.state().right, expected);
            assert_eq!(b.state().selected, Some(insertion));
        }
    }
}

#[test]
fn non_passthrough_layered_panel_accepts_body_transfers_over_paint_only_children() {
    for mode in [DragReorderMode::Live, DragReorderMode::OnDrop] {
        let mut b = TestBackend::new(EmptyTransfer {
            body_targets: true,
            layered_body: true,
            mode,
            ..Default::default()
        });
        b.set_viewport(Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 11,
        });
        b.render();
        b.send_mouse(mouse(1, 0, MouseKind::Down(MouseButton::Left)))
            .unwrap();
        b.send_mouse(mouse(1, 9, MouseKind::Drag(MouseButton::Left)))
            .unwrap();
        b.send_mouse(mouse(1, 9, MouseKind::Up(MouseButton::Left)))
            .unwrap();
        assert!(b.state().left.is_empty());
        assert_eq!(b.state().right, ["Agents"]);
    }
}

#[derive(Default)]
struct OnDropSwapPreviewApp;

#[derive(Default)]
struct OnDropSwapPreviewState {
    tabs: Vec<String>,
    active: usize,
    reorders: Vec<(usize, usize)>,
    numbered: bool,
}

#[derive(Clone)]
enum OnDropSwapPreviewMsg {
    Select(TabsEvent),
    Reorder(DraggableTabReorderEvent),
}

impl Component for OnDropSwapPreviewApp {
    type State = OnDropSwapPreviewState;
    type Message = OnDropSwapPreviewMsg;
    type Properties = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {
        OnDropSwapPreviewState {
            tabs: vec!["one".into(), "two".into(), "three".into(), "four".into()],
            active: 0,
            reorders: Vec::new(),
            numbered: false,
        }
    }

    fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
        match msg {
            OnDropSwapPreviewMsg::Select(event) => ctx.state.active = event.index,
            OnDropSwapPreviewMsg::Reorder(event) => {
                ctx.state.reorders.push((event.from, event.to));
                let tabs = &ctx.state.tabs;
                let order = event.order(tabs.len(), |index| tabs[index].starts_with('-'));
                ctx.state.active = order
                    .iter()
                    .position(|&index| index == ctx.state.active)
                    .expect("active tab");
                ctx.state.tabs = order.iter().map(|&index| tabs[index].clone()).collect();
            }
        }
        Update::full()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let mut bar = DraggableTabBar::new();
        if ctx.state.numbered {
            bar = bar.position_label(|position, label| format!("{}:{label}", position + 1).into());
        }
        bar.tabs(
            ctx.state
                .tabs
                .iter()
                .map(|label| DraggableTab::new(label.as_str()).vacant(label.starts_with('-'))),
        )
        .selected(ctx.state.active)
        .reorder_mode(DragReorderMode::OnDrop)
        .divider(' ')
        .show_close_buttons(false)
        .show_overflow_controls(false)
        .active_style(Style::new().bg(Color::Blue))
        .height(Length::Px(1))
        .on_select(ctx.link().callback(OnDropSwapPreviewMsg::Select))
        .on_reorder(ctx.link().callback(OnDropSwapPreviewMsg::Reorder))
        .into()
    }
}

#[test]
fn on_drop_reorder_previews_the_moved_tabs_before_release_and_clears_when_returning_home() {
    let mut b = TestBackend::new(OnDropSwapPreviewApp);
    b.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 1,
    });
    b.render();

    let row_text = |b: &mut TestBackend<OnDropSwapPreviewApp>| -> String {
        b.render();
        b.capture_frame().to_fixed_grid_lines()[0].clone()
    };

    let initial = row_text(&mut b);
    let one_x = initial.find("one").expect("first tab") as u16;
    let four_x = initial.find("four").expect("fourth tab") as u16;

    b.send_mouse(mouse(one_x, 0, MouseKind::Down(MouseButton::Left)))
        .unwrap();
    b.send_mouse(mouse(four_x, 0, MouseKind::Drag(MouseButton::Left)))
        .unwrap();

    assert!(
        b.state().reorders.is_empty(),
        "OnDrop must not emit reorder before mouse release"
    );
    let preview = row_text(&mut b);
    let preview_two = preview.find("two").expect("second tab shifts left");
    let preview_three = preview.find("three").expect("third tab shifts left");
    let preview_four = preview.find("four").expect("fourth tab shifts left");
    let preview_one = preview
        .find("one")
        .expect("source tab moves into target slot");
    assert!(
        preview_two < preview_three && preview_three < preview_four && preview_four < preview_one,
        "expected `two three four one` during drag preview, got {preview:?}"
    );
    let frame = b.capture_frame();
    assert_eq!(
        frame.cell(preview_one as u16, 0).bg,
        Color::Blue,
        "active styling follows the dragged tab to its previewed drop slot"
    );
    assert_ne!(
        frame.cell(preview_two as u16, 0).bg,
        Color::Blue,
        "shifted intermediate tabs keep their inactive style"
    );

    // Dragging back onto the source slot clears the preview and cancels on release.
    b.send_mouse(mouse(one_x, 0, MouseKind::Drag(MouseButton::Left)))
        .unwrap();
    let home = row_text(&mut b);
    assert_eq!(
        home, initial,
        "returning to source slot restores original order"
    );
    b.send_mouse(mouse(one_x, 0, MouseKind::Up(MouseButton::Left)))
        .unwrap();
    assert!(b.state().reorders.is_empty());

    // Dragging to the fourth tab and releasing commits the move.
    b.send_mouse(mouse(one_x, 0, MouseKind::Down(MouseButton::Left)))
        .unwrap();
    b.send_mouse(mouse(four_x, 0, MouseKind::Drag(MouseButton::Left)))
        .unwrap();
    b.send_mouse(mouse(four_x, 0, MouseKind::Up(MouseButton::Left)))
        .unwrap();
    assert_eq!(b.state().reorders, vec![(0, 3)]);
    assert_eq!(row_text(&mut b), preview);

    // When an intermediate tab is active, its active highlight shifts with the move preview.
    b.state_mut().tabs = vec!["one".into(), "two".into(), "three".into(), "four".into()];
    let reset = row_text(&mut b);
    let one_x = reset.find("one").expect("first tab") as u16;
    let four_x = reset.find("four").expect("fourth tab") as u16;
    b.send_mouse(mouse(one_x, 0, MouseKind::Down(MouseButton::Left)))
        .unwrap();
    b.state_mut().active = 1; // "two" is active while "one" is dragged
    b.send_mouse(mouse(four_x, 0, MouseKind::Drag(MouseButton::Left)))
        .unwrap();
    let shifted_preview = row_text(&mut b);
    let shifted_two = shifted_preview.find("two").expect("shifted active tab");
    let shifted_one = shifted_preview.find("one").expect("moved source tab");
    let frame = b.capture_frame();
    assert_eq!(
        frame.cell(shifted_two as u16, 0).bg,
        Color::Blue,
        "active intermediate tab keeps its active style after shifting left"
    );
    assert_ne!(
        frame.cell(shifted_one as u16, 0).bg,
        Color::Blue,
        "inactive dragged tab stays inactive at its previewed drop slot"
    );
    b.send_mouse(mouse(four_x, 0, MouseKind::Up(MouseButton::Left)))
        .unwrap();
    assert_eq!(b.state().active, 0);
    assert_eq!(row_text(&mut b), shifted_preview);
}

/// Only the tabs up to the vacant slot nearest the drop make room, in either direction, and the drop
/// commits what was previewed. Labels starting with `-` are vacant.
#[test]
fn on_drop_preview_moves_tabs_only_as_far_as_the_nearest_vacant_slot() {
    for (tabs, from, to, expected) in [
        (["-a", "B", "C", "-d"], 2, 0, ["C", "B", "-a", "-d"]),
        (["-a", "B", "C", "-d"], 1, 3, ["-a", "-d", "C", "B"]),
        (["A", "-b", "-c", "D"], 3, 0, ["D", "A", "-c", "-b"]),
        (["A", "-b", "C", "D"], 0, 3, ["-b", "C", "D", "A"]),
        (["A", "B", "C", "-d"], 2, 0, ["C", "A", "B", "-d"]),
    ] {
        let mut b = TestBackend::new(OnDropSwapPreviewApp);
        b.state_mut().tabs = tabs.map(String::from).to_vec();
        // The active highlight must follow its tab through the preview.
        b.state_mut().active = from;
        b.set_viewport(Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 1,
        });
        b.render();
        let initial = b.capture_frame().to_fixed_grid_lines()[0].clone();
        let source = initial.find(tabs[from]).expect("dragged tab") as u16;
        let target = initial.find(tabs[to]).expect("target tab") as u16;
        b.send_mouse(mouse(source, 0, MouseKind::Down(MouseButton::Left)))
            .unwrap();
        b.send_mouse(mouse(target, 0, MouseKind::Drag(MouseButton::Left)))
            .unwrap();
        b.render();
        let frame = b.capture_frame();
        let preview = frame.to_fixed_grid_lines()[0].clone();
        let drawn: Vec<&str> = preview.split_whitespace().collect();
        assert_eq!(drawn, expected, "{tabs:?} dragging {from} to {to}");
        let moved = preview.find(tabs[from]).expect("previewed tab") as u16;
        assert_eq!(frame.cell(moved, 0).bg, Color::Blue, "{preview:?}");

        b.send_mouse(mouse(target, 0, MouseKind::Up(MouseButton::Left)))
            .unwrap();
        b.render();
        assert_eq!(b.state().reorders, [(from, to)]);
        assert_eq!(b.state().tabs, expected);
        assert_eq!(b.state().active, to);
        let committed = b.capture_frame().to_fixed_grid_lines()[0].clone();
        assert_eq!(committed, preview, "the drop reads as previewed");
    }
}

/// A slot number belongs to where a tab is drawn, so the tabs an `OnDrop` preview moves name the
/// slots they move into, and the committed order then reads the same.
#[test]
fn on_drop_preview_formats_position_labels_at_the_previewed_slots() {
    let mut b = TestBackend::new(OnDropSwapPreviewApp);
    b.state_mut().numbered = true;
    b.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 1,
    });
    let row_text = |b: &mut TestBackend<OnDropSwapPreviewApp>| -> String {
        b.render();
        b.capture_frame().to_fixed_grid_lines()[0].clone()
    };

    let initial = row_text(&mut b);
    for label in ["1:one", "2:two", "3:three", "4:four"] {
        assert!(initial.contains(label), "{label} missing from {initial:?}");
    }
    let one_x = initial.find("1:one").expect("first tab") as u16;
    let four_x = initial.find("4:four").expect("fourth tab") as u16;

    b.send_mouse(mouse(one_x, 0, MouseKind::Down(MouseButton::Left)))
        .unwrap();
    b.send_mouse(mouse(four_x, 0, MouseKind::Drag(MouseButton::Left)))
        .unwrap();
    let preview = row_text(&mut b);
    let slots: Vec<usize> = ["1:two", "2:three", "3:four", "4:one"]
        .iter()
        .map(|label| {
            preview
                .find(label)
                .unwrap_or_else(|| panic!("{label} missing from preview {preview:?}"))
        })
        .collect();
    assert!(
        slots.windows(2).all(|pair| pair[0] < pair[1]),
        "every tab names the slot the preview draws it in, got {preview:?}"
    );

    b.send_mouse(mouse(four_x, 0, MouseKind::Up(MouseButton::Left)))
        .unwrap();
    assert_eq!(b.state().reorders, vec![(0, 3)]);
    assert_eq!(
        row_text(&mut b),
        preview,
        "the committed order reads exactly as previewed"
    );
}

struct TabDropZoneApp {
    accept_group: &'static str,
}

#[derive(Default)]
struct TabDropZoneState {
    top: Vec<String>,
    bottom: Vec<String>,
    dragging: bool,
    hovered_zone: bool,
    events: Vec<String>,
}

#[derive(Clone)]
enum TabDropZoneMsg {
    DragStart(DraggableTabDragStartEvent),
    DragEnd(DraggableTabDragEndEvent),
    Transfer(DraggableTabTransferEvent),
    ZoneOver(Option<String>, usize),
    ZoneLeave,
    ZoneDrop(Option<String>, usize),
}

impl Component for TabDropZoneApp {
    type State = TabDropZoneState;
    type Message = TabDropZoneMsg;
    type Properties = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {
        TabDropZoneState {
            top: vec!["Files".to_string(), "Git".to_string()],
            bottom: vec!["Panes".to_string()],
            ..TabDropZoneState::default()
        }
    }

    fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
        match msg {
            TabDropZoneMsg::DragStart(event) => {
                ctx.state.dragging = true;
                ctx.state.events.push(format!(
                    "start:{}:{}",
                    event.bar_id.as_deref().unwrap_or(""),
                    event.index
                ));
            }
            TabDropZoneMsg::DragEnd(event) => {
                ctx.state.dragging = false;
                ctx.state.hovered_zone = false;
                ctx.state.events.push(format!(
                    "end:{}:{}:{}",
                    event.bar_id.as_deref().unwrap_or(""),
                    event.index,
                    event.cancelled
                ));
            }
            TabDropZoneMsg::Transfer(event) => {
                let (from, to) = if event.from_bar.as_ref() == "top" {
                    (&mut ctx.state.top, &mut ctx.state.bottom)
                } else {
                    (&mut ctx.state.bottom, &mut ctx.state.top)
                };
                let tab = from.remove(event.from);
                to.insert(event.to, tab);
                ctx.state.events.push(format!(
                    "transfer:{}:{}->{}:{}",
                    event.from_bar, event.from, event.to_bar, event.to
                ));
            }
            TabDropZoneMsg::ZoneOver(bar_id, index) => {
                if !ctx.state.hovered_zone {
                    ctx.state.hovered_zone = true;
                    ctx.state.events.push(format!(
                        "over:{}:{}",
                        bar_id.as_deref().unwrap_or(""),
                        index
                    ));
                }
            }
            TabDropZoneMsg::ZoneLeave => {
                ctx.state.hovered_zone = false;
                ctx.state.events.push("leave".to_string());
            }
            TabDropZoneMsg::ZoneDrop(bar_id, index) => {
                ctx.state.events.push(format!(
                    "drop:{}:{}",
                    bar_id.as_deref().unwrap_or(""),
                    index
                ));
            }
        }
        Update::full()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let bar = |id: &'static str, tabs: &[String]| -> Element {
            DraggableTabBar::new()
                .tabs(tabs.iter().map(|t| DraggableTab::new(t.as_str())))
                .bar_id(id)
                .drag_group("sidebar")
                .reorder_mode(DragReorderMode::Live)
                .height(Length::Px(1))
                .on_transfer(ctx.link().callback(TabDropZoneMsg::Transfer))
                .on_drag_start(ctx.link().callback(TabDropZoneMsg::DragStart))
                .on_drag_end(ctx.link().callback(TabDropZoneMsg::DragEnd))
                .key(id)
        };
        let mut stack = VStack::new()
            .child(bar("top", &ctx.state.top))
            .child(bar("bottom", &ctx.state.bottom))
            .child(Spacer::new().height(Length::Flex(1)));
        if ctx.state.dragging {
            let over_cb = ctx.link().callback(|event: DragOverEvent| {
                let payload = event
                    .payload
                    .downcast_ref::<DraggableTabDragPayload>()
                    .expect("tab drag payload");
                TabDropZoneMsg::ZoneOver(
                    payload.bar_id.as_deref().map(str::to_owned),
                    payload.index,
                )
            });
            let drop_cb = ctx.link().callback(|event: DropEvent| {
                let payload = event
                    .payload
                    .downcast_ref::<DraggableTabDragPayload>()
                    .expect("tab drag payload");
                TabDropZoneMsg::ZoneDrop(
                    payload.bar_id.as_deref().map(str::to_owned),
                    payload.index,
                )
            });
            stack = stack.child(
                DropTarget::new()
                    .accept_group(self.accept_group)
                    .on_drag_over(over_cb)
                    .on_drag_leave(ctx.link().callback(|_| TabDropZoneMsg::ZoneLeave))
                    .on_drop(drop_cb)
                    .child(Text::new("New panel").height(Length::Px(3)))
                    .key("new-panel-zone"),
            );
        }
        stack.into()
    }
}

#[test]
fn tab_drag_lifecycle_and_drop_target_interop_follow_live_transfers() {
    let mut b = TestBackend::new(TabDropZoneApp {
        accept_group: "sidebar",
    });
    b.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 30,
        h: 8,
    });
    b.render();

    // Plain click does not start a drag.
    b.send_mouse(mouse(1, 0, MouseKind::Down(MouseButton::Left)))
        .unwrap();
    b.send_mouse(mouse(1, 0, MouseKind::Up(MouseButton::Left)))
        .unwrap();
    assert!(b.state().events.is_empty());

    // Drag tab 0 from "top" -> live transfer into "bottom" -> drop onto the dynamic DropTarget.
    b.send_mouse(mouse(1, 0, MouseKind::Down(MouseButton::Left)))
        .unwrap();
    b.send_mouse(mouse(1, 1, MouseKind::Drag(MouseButton::Left)))
        .unwrap();
    b.render();
    assert!(b.state().dragging, "on_drag_start mounts the drop zone");

    // Hover the drop zone at y=6, leave to y=3, re-enter y=6, then release.
    b.send_mouse(mouse(5, 6, MouseKind::Drag(MouseButton::Left)))
        .unwrap();
    assert!(b.state().hovered_zone);
    b.send_mouse(mouse(5, 3, MouseKind::Drag(MouseButton::Left)))
        .unwrap();
    assert!(!b.state().hovered_zone);
    b.send_mouse(mouse(5, 6, MouseKind::Drag(MouseButton::Left)))
        .unwrap();
    b.send_mouse(mouse(5, 6, MouseKind::Up(MouseButton::Left)))
        .unwrap();

    assert!(!b.state().dragging);
    assert_eq!(
        b.state().events,
        vec![
            "start:top:0",
            "transfer:top:0->bottom:0",
            "over:bottom:0",
            "leave",
            "over:bottom:0",
            "drop:bottom:0",
            "leave",
            "end:bottom:0:false",
        ]
    );
}

#[test]
fn tab_drag_ignores_drop_target_with_mismatched_group() {
    let mut b = TestBackend::new(TabDropZoneApp {
        accept_group: "other",
    });
    b.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 30,
        h: 8,
    });
    b.render();

    b.send_mouse(mouse(1, 0, MouseKind::Down(MouseButton::Left)))
        .unwrap();
    b.send_mouse(mouse(2, 0, MouseKind::Drag(MouseButton::Left)))
        .unwrap();
    b.render();
    b.send_mouse(mouse(5, 6, MouseKind::Drag(MouseButton::Left)))
        .unwrap();
    b.send_mouse(mouse(5, 6, MouseKind::Up(MouseButton::Left)))
        .unwrap();

    assert_eq!(b.state().events, vec!["start:top:0", "end:top:0:false"]);
}
