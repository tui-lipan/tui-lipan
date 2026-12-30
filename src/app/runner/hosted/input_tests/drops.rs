use super::*;
use crate::{
    dnd::{
        DataTarget, DirectDrop, DragPosition, DropOperation, DropOperations, ProgramCommand,
        TEXT_PLAIN, TaggedEvent, TerminalEvent, URI_LIST,
    },
    host::{HostCall, PaneFrameHandle, PaneInput, RecordingHost},
    widgets::{TerminalScreen, TerminalScreenHandle},
};

type Events = Rc<RefCell<Vec<DirectDrop>>>;

fn accepting_frame() -> std::sync::Arc<crate::host::PaneFrame> {
    let mut frame = child_frame();
    std::sync::Arc::get_mut(&mut frame)
        .unwrap()
        .accept_direct_drops(true);
    frame
}

fn recipient(events: &Events) -> PaneFrameHandle {
    let events = events.clone();
    PaneFrameHandle::new(accepting_frame())
        .drag_and_drop(true)
        .on_input(move |input| {
            let mut bytes = Vec::new();
            input.write_to(&mut bytes).unwrap();
            let HostEvent::DirectDrop(event) = PaneInput::read_from(&bytes[..]).unwrap() else {
                panic!("unexpected pane input");
            };
            let completed = matches!(event, DirectDrop::Files { .. } | DirectDrop::Text { .. });
            assert_eq!(input.is_drop(), completed);
            assert_eq!(input.is_activation(), completed);
            events.borrow_mut().push(event);
            true
        })
}

struct Pair {
    app: HostedApp<Shown>,
    host: RecordingHost,
    left: Events,
    right: Events,
    right_handle: PaneFrameHandle,
    outer: Log,
}

impl Pair {
    fn new() -> Self {
        let left = Events::default();
        let right = Events::default();
        let a = recipient(&left);
        let b = recipient(&right);
        let right_handle = b.clone();
        let screen =
            || TerminalScreenHandle::new(Rc::new(RefCell::new(TerminalScreen::new(4, 20, 0))));
        let screens = [screen(), screen()];
        let outer = Log::default();
        let view = Rc::new(move |ctx: &Context<Shown>, log: &Log| {
            let pane = |idx: usize, route| {
                Terminal::new()
                    .screen(screens[idx].clone())
                    .width(Length::Px(20))
                    .scrollbar(false)
                    .h_scrollbar(false)
                    .pane_frame(route)
                    .on_input(log_to(log, |_: crate::widgets::TerminalInputEvent| {
                        "pty".into()
                    }))
            };
            let right = match ctx.state.as_str() {
                "off" => b.clone().drag_and_drop(false),
                "refuse" => b.clone().on_input(|_| false),
                "replace" => recipient(&Events::default()),
                _ => b.clone(),
            };
            HStack::new()
                .gap(1)
                .child(pane(0, a.clone()))
                .child(pane(1, right))
                .into()
        });
        let mut profile = HostProfile::new(41, 4, CELL);
        profile.max_surfaces = 4;
        let host = RecordingHost::default();
        let mut app = HostedApp::new(
            App::new(),
            Shown {
                view,
                log: outer.clone(),
            },
            (),
            profile,
            host.clone(),
        )
        .unwrap();
        settle(&mut app);
        Self {
            app,
            host,
            left,
            right,
            right_handle,
            outer,
        }
    }

    fn send(&mut self, event: TerminalEvent) -> Vec<ProgramCommand> {
        self.app.dispatch(HostEvent::DragAndDrop(TaggedEvent {
            client_id: Some(5),
            event,
        }));
        settle(&mut self.app);
        self.host
            .take()
            .into_iter()
            .filter_map(|call| match call {
                HostCall::DragAndDrop(command) => {
                    assert_eq!(command.client_id, Some(5));
                    Some(command.command)
                }
                _ => None,
            })
            .collect()
    }

    fn change(&mut self, state: &str) {
        self.app.runner.core.ctx.link().send(state.to_string());
        settle(&mut self.app);
    }
}

fn at(x: i32) -> DragPosition {
    DragPosition {
        cell_x: x as u32 / 10,
        cell_y: 1,
        pixel_x: x,
        pixel_y: 37,
    }
}

fn over(x: i32, initial: bool) -> TerminalEvent {
    TerminalEvent::DragOver {
        position: at(x),
        operations: DropOperations::COPY,
        mimes: initial.then(|| vec![TEXT_PLAIN.into()]),
    }
}

fn release(files: bool) -> TerminalEvent {
    TerminalEvent::Drop {
        position: at(234),
        operations: DropOperations::EITHER,
        mimes: if files {
            vec![TEXT_PLAIN.into(), URI_LIST.into()]
        } else {
            vec![TEXT_PLAIN.into()]
        },
    }
}

fn data(index: u32, bytes: &[u8], end: bool) -> TerminalEvent {
    TerminalEvent::Data {
        target: DataTarget::Mime { index },
        kind: None,
        remote: false,
        bytes: bytes.to_vec(),
        end,
    }
}

#[test]
fn crossing_panes_and_host_chrome_restores_the_offer_and_delivers_one_copy() {
    let mut pair = Pair::new();
    let accepted = ProgramCommand::DropStatus {
        operation: DropOperation::Copy,
        mimes: Some(vec![TEXT_PLAIN.into()]),
    };
    for event in [over(199, true), over(210, false)] {
        assert_eq!(pair.send(event), std::slice::from_ref(&accepted));
    }
    pair.send(over(209, false));
    assert_eq!(pair.send(over(214, false)), [accepted]);
    assert_eq!(*pair.outer.borrow(), ["over text/plain", "leave"]);
    assert_eq!(
        *pair.left.borrow(),
        [
            DirectDrop::Over {
                position: at(199),
                files: false
            },
            DirectDrop::Leave
        ]
    );
    assert_eq!(
        pair.send(release(false)),
        [ProgramCommand::RequestData(DataTarget::Mime { index: 1 })]
    );
    let bytes = "東京\n🐱".as_bytes();
    assert!(pair.send(data(1, &bytes[..1], false)).is_empty());
    assert!(pair.send(data(1, &bytes[1..], false)).is_empty());
    assert_eq!(
        pair.send(data(1, &[], true)),
        [ProgramCommand::FinishDrop {
            operation: DropOperation::Copy
        }]
    );
    assert_eq!(
        *pair.right.borrow(),
        [
            DirectDrop::Over {
                position: at(0),
                files: false
            },
            DirectDrop::Leave,
            DirectDrop::Over {
                position: at(4),
                files: false
            },
            DirectDrop::Text {
                position: at(24),
                text: "東京\n🐱".into()
            },
        ]
    );
    assert_eq!(*pair.outer.borrow(), ["over text/plain", "leave"]);
}

#[test]
fn file_drop_uses_the_release_target_and_cannot_follow_a_replacement() {
    let mut pair = Pair::new();
    pair.send(over(20, true));
    assert_eq!(
        pair.send(release(true)),
        [ProgramCommand::RequestData(DataTarget::Mime { index: 2 })]
    );
    assert_eq!(pair.left.borrow().last(), Some(&DirectDrop::Leave));
    let bytes = b"file:///tmp/one%20two\r\n";
    pair.send(data(2, bytes, false));
    pair.send(data(2, &[], true));
    assert_eq!(
        pair.right.take(),
        [DirectDrop::Files {
            position: at(24),
            paths: vec!["/tmp/one two".into()]
        }]
    );
    for state in ["replace", "off", "refuse"] {
        pair.change("");
        pair.send(release(true));
        pair.send(data(2, bytes, false));
        pair.change(state);
        assert_eq!(
            pair.send(data(2, &[], true)),
            [ProgramCommand::FinishDrop {
                operation: DropOperation::None
            }]
        );
    }
    assert!(pair.right.borrow().is_empty());
    assert!(pair.outer.borrow().is_empty());
}

#[test]
fn untrusted_targets_stay_with_the_host_and_bad_data_never_reaches_a_pane() {
    let mut pair = Pair::new();
    pair.change("off");
    pair.send(over(214, true));
    pair.send(TerminalEvent::DragLeave);
    assert_eq!(pair.outer.take(), ["over text/plain", "leave"]);
    pair.change("");
    pair.send(TerminalEvent::DragOver {
        position: at(214),
        operations: DropOperations::MOVE,
        mimes: Some(vec!["application/x-workspace".into()]),
    });
    pair.send(TerminalEvent::DragLeave);
    assert_eq!(pair.outer.take(), ["over application/x-workspace", "leave"]);
    for bad in [
        data(1, b"wrong index", false),
        data(2, b"file://remote/path", true),
        data(2, &vec![0; 16385], false),
    ] {
        pair.send(release(true));
        assert_eq!(
            pair.send(bad),
            [ProgramCommand::FinishDrop {
                operation: DropOperation::None
            }]
        );
        pair.send(data(2, b"late", true));
    }
    assert!(pair.outer.borrow().is_empty());
    assert!(pair.right.borrow().is_empty());
}

#[test]
fn the_offered_mime_spelling_and_index_survive_negotiation() {
    let mut pair = Pair::new();
    for (mime, files) in [("text/plain;charset=UTF-8", false), ("Text/URI-List", true)] {
        let mimes = vec![TEXT_PLAIN.into(), mime.into()];
        assert_eq!(
            pair.send(TerminalEvent::DragOver {
                position: at(234),
                operations: DropOperations::COPY,
                mimes: Some(mimes.clone()),
            }),
            [ProgramCommand::DropStatus {
                operation: DropOperation::Copy,
                mimes: Some(vec![mime.into()]),
            }]
        );
        assert_eq!(
            pair.right.take(),
            [DirectDrop::Over {
                position: at(24),
                files
            }]
        );
        assert_eq!(
            pair.send(TerminalEvent::Drop {
                position: at(234),
                operations: DropOperations::COPY,
                mimes,
            }),
            [ProgramCommand::RequestData(DataTarget::Mime { index: 2 })]
        );
        pair.send(data(2, b"file:///tmp/one", true));
        assert_eq!(
            pair.right.take(),
            [if files {
                DirectDrop::Files {
                    position: at(24),
                    paths: vec!["/tmp/one".into()],
                }
            } else {
                DirectDrop::Text {
                    position: at(24),
                    text: "file:///tmp/one".into(),
                }
            }]
        );
    }
    assert!(pair.outer.borrow().is_empty());
}

#[test]
fn a_receivers_opt_in_must_last_through_the_entire_copy() {
    let mut pair = Pair::new();
    pair.send(over(214, true));
    pair.send(release(false));
    pair.right_handle.set(child_frame());
    pair.app.request_redraw();
    settle(&mut pair.app);
    assert_eq!(
        pair.right.take(),
        [
            DirectDrop::Over {
                position: at(4),
                files: false
            },
            DirectDrop::Leave
        ]
    );

    pair.right_handle.set(accepting_frame());
    pair.app.request_redraw();
    settle(&mut pair.app);
    assert_eq!(
        pair.send(data(1, b"old transfer", true)),
        [ProgramCommand::FinishDrop {
            operation: DropOperation::None
        }]
    );
    pair.right_handle.set(child_frame());
    pair.app.request_redraw();
    settle(&mut pair.app);
    pair.send(over(214, true));
    assert!(pair.send(release(false)).is_empty());
    assert_eq!(pair.outer.borrow()[0], "over text/plain");
    assert!(pair.outer.borrow()[1].starts_with("Drop"));
    assert!(pair.right.borrow().is_empty());
}
