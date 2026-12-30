use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use tui_lipan::prelude::*;
use tui_lipan::{FocusScope, KeyDispatchPolicy, ScrollAxis, TestBackend};

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyMods::NONE)
}

fn focused_key_str<C: Component>(backend: &TestBackend<C>) -> Option<String> {
    backend.focused_key().map(|k| k.to_string())
}

// ── 1. Three-column model picker with a real SearchPalette ───────────────────

struct ModelPickerApp;

#[derive(Clone)]
enum PickerMsg {
    Query(Arc<str>),
    PickProvider(usize),
    PickLevel(usize),
}

struct PickerState {
    provider: usize,
    query: Arc<str>,
    activated_providers: Vec<usize>,
    activated_levels: Vec<usize>,
    has_levels: bool,
}

impl Default for PickerState {
    fn default() -> Self {
        Self {
            provider: 1,
            query: Arc::from(""),
            activated_providers: Vec::new(),
            activated_levels: Vec::new(),
            has_levels: true,
        }
    }
}

impl Component for ModelPickerApp {
    type Message = PickerMsg;
    type Properties = ();
    type State = PickerState;

    fn create_state(&self, _: &()) -> Self::State {
        PickerState::default()
    }

    fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
        match msg {
            PickerMsg::Query(q) => {
                ctx.state.query = q;
                Update::render()
            }
            PickerMsg::PickProvider(idx) => {
                ctx.state.provider = idx;
                ctx.state.activated_providers.push(idx);
                Update::render()
            }
            PickerMsg::PickLevel(idx) => {
                ctx.state.activated_levels.push(idx);
                Update::render()
            }
        }
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let providers = ["Favorites", "Anthropic", "OpenAI", "Google", "Local"];
        let mut rail = ScrollView::new()
            .width(Length::Px(14))
            .height(Length::Px(3))
            .scrollbar(false);
        for (idx, name) in providers.iter().enumerate() {
            rail = rail.child(
                Button::new(*name)
                    .tab_stop(false)
                    .on_click(ctx.link().callback(move |_| PickerMsg::PickProvider(idx)))
                    .key(format!("rail-{idx}")),
            );
        }

        let palette = SearchPalette::new()
            .input_key("model-search")
            .list_focusable(false)
            .width(Length::Flex(1))
            .items([
                SearchItem::new("GPT-5", "gpt-5"),
                SearchItem::new("Claude Opus", "opus"),
                SearchItem::new("Gemini Pro", "gemini"),
            ])
            .on_query_change(ctx.link().callback(PickerMsg::Query));

        let mut levels = ScrollView::new()
            .width(Length::Px(12))
            .height(Length::Px(3))
            .scrollbar(false);
        if ctx.state.has_levels {
            for (idx, label) in ["Low", "Medium", "High"].iter().enumerate() {
                levels = levels.child(
                    Button::new(*label)
                        .tab_stop(false)
                        .on_click(ctx.link().callback(move |_| PickerMsg::PickLevel(idx)))
                        .key(format!("level-{idx}")),
                );
            }
        } else {
            levels = levels.child(Text::new("None"));
        }

        HStack::new()
            .height(Length::Px(8))
            .child(
                rail.focus_group(
                    FocusGroup::vertical()
                        .current_key(Key::from(format!("rail-{}", ctx.state.provider))),
                ),
            )
            .child(palette)
            .child(levels.focus_group(FocusGroup::vertical()))
            .focus_group(FocusGroup::horizontal().search_key("model-search"))
    }
}

#[test]
fn three_column_model_picker_with_real_search_palette() {
    let mut backend = TestBackend::new_with_app(
        App::new().focus_policy(FocusPolicy::Auto),
        ModelPickerApp,
        (),
    );
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 60,
        h: 12,
    });
    backend.render();

    // Auto startup lands on the first column's current_key ("rail-1").
    assert_eq!(focused_key_str(&backend).as_deref(), Some("rail-1"));

    // Vertical arrows navigate within the provider rail without activating anything,
    // and reveal offscreen items in the 3-row ScrollView.
    backend.send_key(key(KeyCode::End)).unwrap();
    assert_eq!(focused_key_str(&backend).as_deref(), Some("rail-4"));
    assert!(backend.state().activated_providers.is_empty());
    let text = backend.capture_frame().plain_text();
    assert!(
        text.contains("Local"),
        "End should reveal offscreen Local provider:\n{text}"
    );

    // Space on a focused Button still activates it rather than typing into search.
    backend.send_key(key(KeyCode::Char(' '))).unwrap();
    assert_eq!(backend.state().activated_providers, vec![4]);
    assert_eq!(backend.state().query.as_ref(), "");
    assert_eq!(focused_key_str(&backend).as_deref(), Some("rail-4"));

    // Right crosses from the provider rail into SearchPalette's input.
    backend.send_key(key(KeyCode::Right)).unwrap();
    assert_eq!(focused_key_str(&backend).as_deref(), Some("model-search"));

    // Right while query is empty crosses into the reasoning levels column.
    backend.send_key(key(KeyCode::Right)).unwrap();
    assert_eq!(focused_key_str(&backend).as_deref(), Some("level-0"));

    // Move down inside levels, then return left to SearchPalette.
    backend.send_key(key(KeyCode::Down)).unwrap();
    assert_eq!(focused_key_str(&backend).as_deref(), Some("level-1"));
    backend.send_key(key(KeyCode::Left)).unwrap();
    assert_eq!(focused_key_str(&backend).as_deref(), Some("model-search"));

    // Returning right remembers level-1.
    backend.send_key(key(KeyCode::Right)).unwrap();
    assert_eq!(focused_key_str(&backend).as_deref(), Some("level-1"));

    // Type-to-search from a side column: key press, text event, and paste all focus
    // model-search, move caret to the end, and append without losing any character.
    backend.send_key(key(KeyCode::Char('g'))).unwrap();
    assert_eq!(focused_key_str(&backend).as_deref(), Some("model-search"));
    assert_eq!(backend.state().query.as_ref(), "g");

    // Non-empty query: Left at start and Home/End must NOT leave the search input.
    backend.send_key(key(KeyCode::Left)).unwrap();
    backend.send_key(key(KeyCode::Left)).unwrap();
    assert_eq!(focused_key_str(&backend).as_deref(), Some("model-search"));
    backend.send_key(key(KeyCode::Home)).unwrap();
    backend.send_key(key(KeyCode::End)).unwrap();
    assert_eq!(focused_key_str(&backend).as_deref(), Some("model-search"));

    // Focus rail explicitly, then deliver a text event and a paste; both append to "g".
    backend.focus_key(&Key::from("rail-0"));
    backend.render();
    backend.send_text("pt").unwrap();
    assert_eq!(focused_key_str(&backend).as_deref(), Some("model-search"));
    assert_eq!(backend.state().query.as_ref(), "gpt");

    backend.focus_key(&Key::from("rail-0"));
    backend.render();
    backend.send_paste("-5").unwrap();
    assert_eq!(focused_key_str(&backend).as_deref(), Some("model-search"));
    assert_eq!(backend.state().query.as_ref(), "gpt-5");

    // When the levels column has no focusable items, Right from empty search stays put.
    backend.state_mut().has_levels = false;
    backend.render();
    for _ in 0..5 {
        backend.send_key(key(KeyCode::Backspace)).unwrap();
    }
    assert_eq!(backend.state().query.as_ref(), "");
    backend.send_key(key(KeyCode::Right)).unwrap();
    assert_eq!(focused_key_str(&backend).as_deref(), Some("model-search"));
}

#[test]
fn type_to_search_burst_does_not_lose_first_character() {
    let mut backend = TestBackend::new_with_app(
        App::new().focus_policy(FocusPolicy::Auto),
        ModelPickerApp,
        (),
    );
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 60,
        h: 12,
    });
    backend.render();
    assert_eq!(focused_key_str(&backend).as_deref(), Some("rail-1"));

    // Simulate a burst of queued keys before the next render: send_key pumps each key,
    // so also test back-to-back key events on the same tree without intervening renders.
    for ch in ['c', 'l', 'a'] {
        backend.send_key(key(KeyCode::Char(ch))).unwrap();
    }
    assert_eq!(focused_key_str(&backend).as_deref(), Some("model-search"));
    assert_eq!(backend.state().query.as_ref(), "cla");
}

// ── 2. Nested groups, Tab stops, single_tab_stop(false), and single-group overlay ──

struct TabLayoutApp {
    shared_keys: bool,
}

#[derive(Default)]
struct TabLayoutState {
    show_modal: bool,
    single_tab_stop: bool,
    modal_clicked: usize,
    moves: Vec<Key>,
}

#[derive(Clone)]
enum TabLayoutMsg {
    Move(Key),
    ModalBtn(usize),
    CloseModal,
}

impl Component for TabLayoutApp {
    type Message = TabLayoutMsg;
    type Properties = ();
    type State = TabLayoutState;

    fn create_state(&self, _: &()) -> Self::State {
        TabLayoutState {
            show_modal: false,
            single_tab_stop: true,
            modal_clicked: 0,
            moves: Vec::new(),
        }
    }

    fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
        match msg {
            TabLayoutMsg::Move(key) => {
                ctx.state.moves.push(key);
                Update::none()
            }
            TabLayoutMsg::ModalBtn(n) => {
                ctx.state.modal_clicked = n;
                Update::render()
            }
            TabLayoutMsg::CloseModal => {
                ctx.state.show_modal = false;
                Update::render()
            }
        }
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let single = ctx.state.single_tab_stop;
        let row1 = HStack::new()
            .height(Length::Px(1))
            .child(Button::new("R1A").tab_stop(false).key("r1a"))
            .child(Button::new("R1B").tab_stop(false).key("r1b"))
            .focus_group(FocusGroup::horizontal().single_tab_stop(single));
        let row1 = if self.shared_keys {
            row1.key("tools")
        } else {
            row1
        };
        let row2 = HStack::new()
            .height(Length::Px(1))
            .child(
                Button::new("R2A")
                    .on_click(Callback::new(|_| {}))
                    .key("r2a"),
            )
            .child(Button::new("R2B").key("r2b"))
            .focus_group(
                FocusGroup::horizontal()
                    .single_tab_stop(single)
                    .on_move(ctx.link().callback(TabLayoutMsg::Move)),
            )
            .key("tools");
        let nested = VStack::new()
            .height(Length::Px(2))
            .child(VStack::new().child(row1))
            .child(VStack::new().child(row2))
            .focus_group(
                FocusGroup::vertical()
                    .single_tab_stop(single)
                    .on_move(ctx.link().callback(TabLayoutMsg::Move)),
            );

        let mut root = VStack::new()
            .child(Button::new("Before").key("before"))
            .child(nested)
            .child(Button::new("After").key("after"));

        if ctx.state.show_modal {
            root = root.child(
                Modal::new()
                    .title("Confirm")
                    .on_close(ctx.link().callback(|_| TabLayoutMsg::CloseModal))
                    .child(
                        ScrollView::new()
                            .height(Length::Px(1))
                            .scrollbar(false)
                            .child(Text::new("prompt"))
                            .child(
                                HStack::new()
                                    .height(Length::Px(1))
                                    .child(
                                        Button::new("Cancel")
                                            .tab_stop(false)
                                            .on_click(
                                                ctx.link().callback(|_| TabLayoutMsg::ModalBtn(1)),
                                            )
                                            .key("modal-cancel"),
                                    )
                                    .child(
                                        Button::new("Delete")
                                            .tab_stop(false)
                                            .on_click(
                                                ctx.link().callback(|_| TabLayoutMsg::ModalBtn(2)),
                                            )
                                            .key("modal-delete"),
                                    )
                                    .focus_group(
                                        FocusGroup::horizontal()
                                            .wrap(true)
                                            .current_key(Key::from("modal-delete")),
                                    ),
                            )
                            .virtualize(false),
                    ),
            );
        }

        root.into()
    }
}

#[test]
fn nested_tab_stops_memory_and_single_group_overlay() {
    let mut backend = TestBackend::new_with_app(
        App::new().focus_policy(FocusPolicy::Auto),
        TabLayoutApp { shared_keys: true },
        (),
    );
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 60,
        h: 14,
    });
    backend.render();
    assert_eq!(focused_key_str(&backend).as_deref(), Some("before"));

    // Tab enters the outermost group -> resolves recursively to r1a (even though tab_stop(false)).
    backend.send_key(key(KeyCode::Tab)).unwrap();
    assert_eq!(focused_key_str(&backend).as_deref(), Some("r1a"));

    // Navigate to r2b inside the nested group.
    backend.send_key(key(KeyCode::Down)).unwrap();
    assert_eq!(focused_key_str(&backend).as_deref(), Some("r2a"));
    backend.send_key(key(KeyCode::Right)).unwrap();
    assert_eq!(focused_key_str(&backend).as_deref(), Some("r2b"));

    // Separate toolbar instances can reuse their container key.
    backend.send_key(key(KeyCode::Up)).unwrap();
    backend.send_key(key(KeyCode::Down)).unwrap();
    assert_eq!(focused_key_str(&backend).as_deref(), Some("r2b"));

    // Tab leaves the entire nested group tree straight to "after".
    backend.send_key(key(KeyCode::Tab)).unwrap();
    assert_eq!(focused_key_str(&backend).as_deref(), Some("after"));

    // Shift+Tab re-enters the group and restores r2b recursively!
    backend.send_key(key(KeyCode::BackTab)).unwrap();
    assert_eq!(focused_key_str(&backend).as_deref(), Some("r2b"));

    // Shift+Tab from inside the group leaves straight to "before".
    backend.send_key(key(KeyCode::BackTab)).unwrap();
    assert_eq!(focused_key_str(&backend).as_deref(), Some("before"));

    // single_tab_stop(false): members with tab_stop(true) stay in the Tab ring as usual.
    backend.state_mut().single_tab_stop = false;
    backend.render();
    backend.focus_key(&Key::from("r2a"));
    backend.render();
    backend.send_key(key(KeyCode::Tab)).unwrap();
    assert_eq!(focused_key_str(&backend).as_deref(), Some("r2b"));
    backend.send_key(key(KeyCode::Tab)).unwrap();
    assert_eq!(focused_key_str(&backend).as_deref(), Some("after"));

    // Modal containing only one focus group with tab_stop(false) buttons:
    // auto-focuses current_key ("modal-delete"), arrows work, Enter activates, Esc closes.
    backend.state_mut().show_modal = true;
    backend.render();
    assert_eq!(focused_key_str(&backend).as_deref(), Some("modal-delete"));

    assert!(backend.capture_frame().plain_text().contains("Delete"));
    backend.send_key(key(KeyCode::Left)).unwrap();
    assert_eq!(focused_key_str(&backend).as_deref(), Some("modal-cancel"));
    backend.send_key(key(KeyCode::Left)).unwrap(); // wraps to modal-delete
    assert_eq!(focused_key_str(&backend).as_deref(), Some("modal-delete"));
    backend.send_key(key(KeyCode::Enter)).unwrap();
    assert_eq!(backend.state().modal_clicked, 2);
    backend.send_key(key(KeyCode::Esc)).unwrap();
    assert!(!backend.state().show_modal);
}

// ── 3. Disabled items, FocusScope Exclude/Contain, wrap, Home/End, TextArea ──

struct ScopeAndEditorApp;

#[derive(Default)]
struct ScopeState {
    editor_text: String,
    root_keys: Vec<KeyCode>,
}

#[derive(Clone)]
struct EditorChanged(Arc<str>);

impl Component for ScopeAndEditorApp {
    type Message = EditorChanged;
    type Properties = ();
    type State = ScopeState;

    fn create_state(&self, _: &()) -> Self::State {
        ScopeState::default()
    }

    fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
        ctx.state.editor_text = msg.0.to_string();
        Update::render()
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        ctx.state.root_keys.push(key.code);
        KeyUpdate::unhandled(Update::none())
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let inner = HStack::new()
            .height(Length::Px(1))
            .child(Button::new("Disabled0").disabled(true).key("d0"))
            .child(Button::new("A").key("a"))
            .child(Button::new("Disabled1").disabled(true).key("d1"))
            .child(
                Frame::new()
                    .focus_scope(FocusScope::Exclude)
                    .child(Button::new("Excluded").key("excl")),
            )
            .child(
                Frame::new()
                    .focus_scope(FocusScope::Contain)
                    .child(Button::new("Contained").key("cont")),
            )
            .child(Button::new("B").key("b"))
            .focus_group(FocusGroup::horizontal().current_key(Key::from("d0")));

        let editor = TextArea::new(ctx.state.editor_text.clone())
            .height(Length::Px(3))
            .on_change(
                ctx.link()
                    .callback(|ev: TextAreaEvent| EditorChanged(ev.value)),
            )
            .key("notes");

        ScrollView::new()
            .scroll_wheel_multiplier(20)
            .child(inner)
            .child(editor)
            .child(
                Button::new("Bottom")
                    .on_click(ctx.link().callback(|_| EditorChanged("clicked".into())))
                    .key("bottom"),
            )
            .child(
                Input::new(ctx.state.editor_text.clone())
                    .on_change(
                        ctx.link()
                            .callback(|ev: InputEvent| EditorChanged(ev.value)),
                    )
                    .key("name"),
            )
            .child(Text::new("More").height(Length::Px(16)))
            .focus_group(FocusGroup::vertical())
    }
}

#[test]
fn disabled_scopes_home_end_and_text_area_rules() {
    let mut backend = TestBackend::new_with_app(
        App::new().focus_policy(FocusPolicy::Auto),
        ScopeAndEditorApp,
        (),
    );
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 60,
        h: 10,
    });
    backend.render();

    // current_key("d0") is disabled -> falls back to first enabled item "a".
    assert_eq!(focused_key_str(&backend).as_deref(), Some("a"));

    // Right skips d1, Exclude, and opaque Contain -> lands directly on "b".
    backend.send_key(key(KeyCode::Right)).unwrap();
    assert_eq!(focused_key_str(&backend).as_deref(), Some("b"));

    // Modified arrows are ignored by the group.
    backend
        .send_key(KeyEvent::new(KeyCode::Left, KeyMods::SHIFT))
        .unwrap();
    assert_eq!(focused_key_str(&backend).as_deref(), Some("b"));

    // End at last item of inner group: nothing moves, MUST NOT pass to outer vertical group
    // (which would jump to "bottom"), and root component STILL sees End!
    backend.state_mut().root_keys.clear();
    backend.send_key(key(KeyCode::End)).unwrap();
    assert_eq!(focused_key_str(&backend).as_deref(), Some("b"));
    assert_eq!(backend.state().root_keys, vec![KeyCode::End]);

    // Home moves to "a" within inner group (and is consumed).
    backend.state_mut().root_keys.clear();
    backend.send_key(key(KeyCode::Home)).unwrap();
    assert_eq!(focused_key_str(&backend).as_deref(), Some("a"));
    assert!(backend.state().root_keys.is_empty());

    // Left at start without wrap bubbles to root (nothing moved).
    backend.send_key(key(KeyCode::Left)).unwrap();
    assert_eq!(focused_key_str(&backend).as_deref(), Some("a"));
    assert_eq!(backend.state().root_keys, vec![KeyCode::Left]);

    // Down from inner horizontal group goes up to outer vertical group -> enters "notes" TextArea.
    backend.send_key(key(KeyCode::Down)).unwrap();
    assert_eq!(focused_key_str(&backend).as_deref(), Some("notes"));

    // Empty TextArea: Home/End never move away; Down moves away to "bottom".
    backend.send_key(key(KeyCode::End)).unwrap();
    assert_eq!(focused_key_str(&backend).as_deref(), Some("notes"));
    backend.send_key(key(KeyCode::Down)).unwrap();
    assert_eq!(focused_key_str(&backend).as_deref(), Some("bottom"));

    // Move back up to TextArea, type "hi", then Down must NOT leave a non-empty TextArea.
    backend.send_key(key(KeyCode::Up)).unwrap();
    assert_eq!(focused_key_str(&backend).as_deref(), Some("notes"));
    backend.send_key(key(KeyCode::Char('h'))).unwrap();
    backend.send_key(key(KeyCode::Char('i'))).unwrap();
    assert_eq!(backend.state().editor_text, "hi");
    backend.send_key(key(KeyCode::Down)).unwrap();
    assert_eq!(focused_key_str(&backend).as_deref(), Some("notes"));
}

#[test]
fn offscreen_editors_keep_input_and_hidden_buttons_bubble_enter() {
    for target in ["name", "notes", "bottom"] {
        let mut b = TestBackend::new(ScopeAndEditorApp);
        b.set_viewport(Rect {
            x: 0,
            y: 0,
            w: 60,
            h: 8,
        });
        b.render();
        assert!(b.focus_key(&Key::from(target)));
        b.send_key(key(KeyCode::Char('a'))).unwrap();
        b.send_mouse(MouseEvent {
            kind: tui_lipan::core::event::MouseKind::ScrollDown,
            x: 4,
            y: 0,
            mods: KeyMods::NONE,
        })
        .unwrap();
        b.render();
        let rect = b.rect_of_key(&Key::from(target)).unwrap();
        assert!(
            i32::from(rect.y) + i32::from(rect.h) <= 0,
            "{target}: {rect:?}"
        );
        if target == "bottom" {
            b.state_mut().root_keys.clear();
            b.send_key(key(KeyCode::Enter)).unwrap();
            assert_eq!(b.state().root_keys, [KeyCode::Enter]);
            assert!(b.state().editor_text.is_empty());
        } else {
            b.send_key(key(KeyCode::Char('b'))).unwrap();
            b.send_paste("cd").unwrap();
            b.send_text("界").unwrap();
            assert_eq!(b.state().editor_text, "abcd界", "{target}");
        }
    }
}

// ── 4. Interleaved component & group key order across policies ───────────────

#[derive(Clone)]
struct InnerProps {
    log: Rc<RefCell<Vec<&'static str>>>,
    consume_right: bool,
}

impl PartialEq for InnerProps {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.log, &other.log) && self.consume_right == other.consume_right
    }
}

struct InnerComp;

impl Component for InnerComp {
    type Message = ();
    type Properties = InnerProps;
    type State = ();

    fn create_state(&self, _: &Self::Properties) -> Self::State {}

    fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        ctx.props.log.borrow_mut().push("inner-comp");
        if ctx.props.consume_right && key.code == KeyCode::Right {
            return KeyUpdate::handled(Update::none());
        }
        KeyUpdate::unhandled(Update::none())
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let log = ctx.props.log.clone();
        VStack::new()
            .height(Length::Px(2))
            .child(
                Button::new("Top")
                    .on_key(KeyHandler::new(move |_| {
                        log.borrow_mut().push("widget-on-key");
                        false
                    }))
                    .key("inner-top"),
            )
            .child(Button::new("Bot").key("inner-bot"))
            .focus_group(FocusGroup::vertical())
    }
}

struct OrderRoot {
    log: Rc<RefCell<Vec<&'static str>>>,
}

#[derive(Default)]
struct OrderState {
    consume_right: bool,
}

impl Component for OrderRoot {
    type Message = ();
    type Properties = ();
    type State = OrderState;

    fn create_state(&self, _: &()) -> Self::State {
        OrderState::default()
    }

    fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn on_key(&mut self, _: KeyEvent, _: &mut Context<Self>) -> KeyUpdate {
        self.log.borrow_mut().push("root-comp");
        KeyUpdate::unhandled(Update::none())
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        HStack::new()
            .height(Length::Px(3))
            .child(child(
                || InnerComp,
                InnerProps {
                    log: self.log.clone(),
                    consume_right: ctx.state.consume_right,
                },
            ))
            .child(Button::new("RightCol").key("right-col"))
            .focus_group(FocusGroup::horizontal())
    }
}

#[test]
fn interleaved_component_and_group_key_order_across_policies() {
    for (focus_policy, dispatch_policy) in [
        (FocusPolicy::Auto, KeyDispatchPolicy::WidgetFirst),
        (FocusPolicy::OnDemand, KeyDispatchPolicy::WidgetFirst),
        (FocusPolicy::Manual, KeyDispatchPolicy::AppCommandsFirst),
    ] {
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut backend = TestBackend::new_with_app(
            App::new()
                .focus_policy(focus_policy)
                .key_dispatch_policy(dispatch_policy),
            OrderRoot { log: log.clone() },
            (),
        );
        backend.set_viewport(Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 8,
        });
        backend.render();
        backend.focus_key(&Key::from("inner-top"));
        backend.render();

        // Down: widget on_key runs first, then InnerGroup handles it before InnerComp or Root!
        log.borrow_mut().clear();
        backend.send_key(key(KeyCode::Down)).unwrap();
        assert_eq!(focused_key_str(&backend).as_deref(), Some("inner-bot"));
        assert_eq!(*log.borrow(), vec!["widget-on-key"]);

        // Move back up; Right with InnerComp declining: widget -> InnerComp -> OuterGroup handles
        // it BEFORE Root sees it!
        backend.send_key(key(KeyCode::Up)).unwrap();
        log.borrow_mut().clear();
        backend.send_key(key(KeyCode::Right)).unwrap();
        assert_eq!(focused_key_str(&backend).as_deref(), Some("right-col"));
        assert_eq!(*log.borrow(), vec!["widget-on-key", "inner-comp"]);

        // With InnerComp consuming Right: OuterGroup never moves focus.
        backend.state_mut().consume_right = true;
        backend.focus_key(&Key::from("inner-top"));
        backend.render();
        log.borrow_mut().clear();
        backend.send_key(key(KeyCode::Right)).unwrap();
        assert_eq!(focused_key_str(&backend).as_deref(), Some("inner-top"));
        assert_eq!(*log.borrow(), vec!["widget-on-key", "inner-comp"]);

        // Left at left edge without wrap: widget -> InnerComp -> OuterGroup declines -> Root sees it.
        log.borrow_mut().clear();
        backend.send_key(key(KeyCode::Left)).unwrap();
        assert_eq!(focused_key_str(&backend).as_deref(), Some("inner-top"));
        assert_eq!(
            *log.borrow(),
            vec!["widget-on-key", "inner-comp", "root-comp"]
        );
    }
}

// ── 5. Type-to-search edge cases (caret-to-end, disabled/missing target) ────

struct SearchEdgeApp;

struct SearchEdgeState {
    query: String,
    cursor: usize,
    target_disabled: bool,
    search_key: &'static str,
    root_saw: Vec<KeyCode>,
}

impl Default for SearchEdgeState {
    fn default() -> Self {
        Self {
            query: "foo".to_owned(),
            cursor: 1, // caret between 'f' and 'o'
            target_disabled: false,
            search_key: "q",
            root_saw: Vec::new(),
        }
    }
}

#[derive(Clone)]
struct QueryEv(InputEvent);

impl Component for SearchEdgeApp {
    type Message = QueryEv;
    type Properties = ();
    type State = SearchEdgeState;

    fn create_state(&self, _: &()) -> Self::State {
        SearchEdgeState::default()
    }

    fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
        ctx.state.query = msg.0.value.to_string();
        ctx.state.cursor = msg.0.cursor;
        Update::render()
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        ctx.state.root_saw.push(key.code);
        KeyUpdate::unhandled(Update::none())
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        ScrollView::new()
            .child(
                HStack::new()
                    .height(Length::Px(3))
                    .child(Button::new("Item").key("item"))
                    .child(
                        Input::new(ctx.state.query.clone())
                            .cursor(ctx.state.cursor)
                            .disabled(ctx.state.target_disabled)
                            .on_change(ctx.link().callback(QueryEv))
                            .key("q"),
                    )
                    .focus_group(
                        FocusGroup::horizontal()
                            .search_key(ctx.state.search_key)
                            .wrap(true)
                            .previous_keys(KeyCode::Up.into())
                            .next_keys("h, l, down, shift-1, g g, wheelup".parse().unwrap()),
                    ),
            )
            .into()
    }
}

#[test]
fn extra_keys_precede_search_and_scrolling_but_leave_typing_to_the_editor() {
    let mut b = TestBackend::new_with_app(
        App::new().focus_policy(FocusPolicy::Auto),
        SearchEdgeApp,
        (),
    );
    b.state_mut().query.clear();
    b.render();
    b.send_key(key(KeyCode::Char('l'))).unwrap();
    assert_eq!(focused_key_str(&b).as_deref(), Some("q"));
    assert!(b.state().query.is_empty());
    b.send_key(key(KeyCode::Up)).unwrap();
    assert_eq!(focused_key_str(&b).as_deref(), Some("item"));
    b.send_key(KeyEvent::new(KeyCode::Char('&'), KeyMods::SHIFT).with_unshifted(Some('1')))
        .unwrap();
    assert_eq!(focused_key_str(&b).as_deref(), Some("q"));
    assert!(b.state().query.is_empty());
    b.send_key(key(KeyCode::Char('h'))).unwrap();
    b.send_key(key(KeyCode::Up)).unwrap();
    b.send_key(key(KeyCode::Up)).unwrap(); // Already at the start, the input declines.
    assert_eq!(focused_key_str(&b).as_deref(), Some("q"));
    assert_eq!(b.state().query, "h");
    b.send_key(key(KeyCode::Delete)).unwrap();
    b.send_key(key(KeyCode::Up)).unwrap();
    assert_eq!(focused_key_str(&b).as_deref(), Some("item"));
    b.send_key(key(KeyCode::Char('g'))).unwrap();
    assert_eq!(b.state().query, "g");
}

#[test]
fn type_to_search_appends_at_end_and_skips_missing_or_disabled_target() {
    let mut backend = TestBackend::new_with_app(
        App::new().focus_policy(FocusPolicy::Auto),
        SearchEdgeApp,
        (),
    );
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 6,
    });
    backend.render();
    assert_eq!(focused_key_str(&backend).as_deref(), Some("item"));

    // Existing query "foo" with caret at 1: typing 'x' puts caret at end -> "foox", cursor 4.
    backend.send_key(key(KeyCode::Char('x'))).unwrap();
    assert_eq!(focused_key_str(&backend).as_deref(), Some("q"));
    assert_eq!(backend.state().query, "foox");
    assert_eq!(backend.state().cursor, 4);

    // Disabled target: no forwarding, focus stays on "item", root still sees the key.
    backend.state_mut().target_disabled = true;
    backend.focus_key(&Key::from("item"));
    backend.render();
    backend.state_mut().root_saw.clear();
    backend.send_key(key(KeyCode::Char('z'))).unwrap();
    assert_eq!(focused_key_str(&backend).as_deref(), Some("item"));
    assert_eq!(backend.state().query, "foox");
    assert_eq!(backend.state().root_saw, vec![KeyCode::Char('z')]);

    // Missing target: no forwarding, paste and text also decline cleanly.
    backend.state_mut().target_disabled = false;
    backend.state_mut().search_key = "does-not-exist";
    backend.render();
    assert!(!backend.send_paste("nope").unwrap());
    assert_eq!(focused_key_str(&backend).as_deref(), Some("item"));
    assert_eq!(backend.state().query, "foox");
}

// ── 6. Nested ScrollView reveal (vertical + horizontal) & rsx!/ui! macros ───

struct ScrollRevealApp;

impl Component for ScrollRevealApp {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _: &()) -> Self::State {}

    fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _: &Context<Self>) -> Element {
        let mut h_row = HStack::new()
            .height(Length::Px(1))
            .width(Length::Px(50))
            .gap(1);
        for i in 0..6 {
            h_row = h_row.child(
                Button::filled(format!("Col{i}"))
                    .width(Length::Px(6))
                    .key(format!("col-{i}")),
            );
        }
        let h_scroll = ScrollView::new()
            .axis(ScrollAxis::Horizontal)
            .width(Length::Px(16))
            .height(Length::Px(1))
            .h_scrollbar(false)
            .child(h_row.focus_group(FocusGroup::horizontal()));

        VStack::new()
            .child(
                ScrollView::new()
                    .height(Length::Px(3))
                    .width(Length::Px(16))
                    .scrollbar(false)
                    .child(Text::new("Header 0"))
                    .child(Text::new("Header 1"))
                    .child(Text::new("Header 2"))
                    .child(Text::new("Header 3"))
                    .child(h_scroll)
                    .focus_group(FocusGroup::vertical()),
            )
            .into()
    }
}

#[test]
fn moving_focus_reveals_target_in_nested_scroll_views() {
    let mut backend = TestBackend::new_with_app(
        App::new().focus_policy(FocusPolicy::Auto),
        ScrollRevealApp,
        (),
    );
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 5,
    });
    backend.render();
    assert_eq!(focused_key_str(&backend).as_deref(), Some("col-0"));
    let before = backend.capture_frame().plain_text();
    assert!(before.contains("Col0"), "{before}");
    assert!(!before.contains("Col5"), "{before}");

    // Move to the rightmost button in the horizontal ScrollView nested inside the vertical one.
    backend.send_key(key(KeyCode::End)).unwrap();
    assert_eq!(focused_key_str(&backend).as_deref(), Some("col-5"));

    let text = backend.capture_frame().plain_text();
    assert!(
        text.contains("Col5") && !text.contains("Header 0"),
        "End should reveal Col5 in both vertical and horizontal ScrollViews:\n{text}"
    );
}

enum VirtualRows {
    Eager,
    Lazy,
    Transcript,
    Sparse(bool, Rc<std::cell::Cell<usize>>),
}

impl Component for VirtualRows {
    type Message = Key;
    type Properties = ();
    type State = Vec<Key>;
    fn create_state(&self, _: &()) -> Self::State {
        Vec::new()
    }
    fn update(&mut self, key: Key, ctx: &mut Context<Self>) -> Update {
        ctx.state.push(key);
        Update::none()
    }
    fn view(&self, ctx: &Context<Self>) -> Element {
        let row = |i: usize| {
            Button::filled(format!("R{i}"))
                .disabled(i == 54)
                .key(format!("r{i}"))
        };
        let mut view = ScrollView::new().height(Length::Px(3)).scrollbar(false);
        if let Self::Sparse(lazy, built) = self {
            let built = built.clone();
            let click = ctx.link().callback(|_| Key::from("click"));
            let sparse = move |i: usize| {
                built.set(built.get() + 1);
                if matches!(i, 0 | 10) {
                    Button::new(format!("R{i}"))
                        .on_click(click.clone())
                        .key(format!("r{i}"))
                } else {
                    Text::new(format!("line {i}")).key(format!("r{i}"))
                }
            };
            view = if *lazy {
                view.lazy_children(300, |i| format!("r{i}").into(), sparse)
            } else {
                view.children(
                    (0..300).map(|i| VStack::new().height(Length::Px(1)).child(sparse(i)).into()),
                )
            };
            return VStack::new().child(view).focus_group(
                FocusGroup::vertical()
                    .wrap(true)
                    .next_keys("j".parse().unwrap())
                    .on_move(ctx.link().callback(|key| key)),
            );
        }
        if matches!(self, Self::Transcript) {
            for i in 0..20 {
                view = view.child(Text::new(format!("Line {i}")).key(format!("line{i}")));
            }
            return VStack::new()
                .child(Button::filled("before"))
                .child(
                    view.focusable(true)
                        .key("log")
                        .focus_group(FocusGroup::horizontal()),
                )
                .into();
        }
        if matches!(self, Self::Lazy) {
            view = view.lazy_children(300, |i| format!("r{i}").into(), row);
        } else {
            for i in 0..300 {
                view = view.child(row(i));
            }
        }
        let group = FocusGroup::vertical()
            .wrap(true)
            .current_key(Key::from("r50"))
            .next_keys("j".parse().unwrap())
            .on_move(ctx.link().callback(|key| key));
        if matches!(self, Self::Lazy) {
            view.focus_group(group)
        } else {
            VStack::new().child(view).focus_group(group)
        }
    }
}

#[test]
fn group_seeks_rows_before_paint_and_before_the_next_repeat() {
    for lazy in [false, true] {
        let mut b = TestBackend::new_with_app_and_viewport(
            App::new().focus_policy(FocusPolicy::Auto),
            if lazy {
                VirtualRows::Lazy
            } else {
                VirtualRows::Eager
            },
            (),
            Rect {
                x: 0,
                y: 0,
                w: 18,
                h: 3,
            },
        );
        assert_eq!(focused_key_str(&b).as_deref(), Some("r50"));
        assert!(b.capture_frame().plain_text().contains("R50"));
        assert!(b.rect_of_key(&Key::from("r299")).is_none());
        for i in (51..65).filter(|i| *i != 54) {
            b.send_key_repeat(key(if lazy {
                KeyCode::Char('j')
            } else {
                KeyCode::Down
            }))
            .unwrap();
            assert_eq!(focused_key_str(&b), Some(format!("r{i}")), "lazy={lazy}");
        }
        for (code, i) in [
            (KeyCode::End, 299),
            (KeyCode::Up, 298),
            (KeyCode::Home, 0),
            (KeyCode::Up, 299),
            (KeyCode::Down, 0),
        ] {
            b.send_key(key(code)).unwrap();
            assert_eq!(focused_key_str(&b), Some(format!("r{i}")), "lazy={lazy}");
            assert!(b.capture_frame().plain_text().contains(&format!("R{i}")));
        }
        let expected = (51..65)
            .filter(|i| *i != 54)
            .chain([299, 298, 0, 299, 0])
            .map(|i| Key::from(format!("r{i}")))
            .collect::<Vec<_>>();
        assert_eq!(b.state(), &expected);
    }
}

#[test]
fn sparse_group_scrolls_one_step_until_a_control_is_close() {
    for lazy in [true, false] {
        let built = Rc::new(std::cell::Cell::new(0));
        let mut b = TestBackend::new_with_app_and_viewport(
            App::new().focus_policy(FocusPolicy::Auto),
            VirtualRows::Sparse(lazy, built.clone()),
            (),
            Rect {
                x: 0,
                y: 0,
                w: 18,
                h: 3,
            },
        );
        built.set(0);
        for top in 1..=5 {
            b.send_key_repeat(key(if lazy {
                KeyCode::Char('j')
            } else {
                KeyCode::Down
            }))
            .unwrap();
            if lazy {
                assert!(built.get() <= 27, "built {} rows", built.get());
            }
            built.set(0);
            assert_eq!(focused_key_str(&b).as_deref(), Some("r0"));
            assert!(
                b.capture_frame()
                    .plain_text()
                    .starts_with(&format!("line {top}"))
            );
            b.send_key(key(KeyCode::Enter)).unwrap();
            assert!(b.state().is_empty());
        }
        b.send_key(key(KeyCode::Down)).unwrap();
        assert_eq!(focused_key_str(&b).as_deref(), Some("r10"));
        assert!(b.capture_frame().plain_text().contains("R10"));
        built.set(0);
        b.send_key(key(KeyCode::Down)).unwrap();
        if lazy {
            assert!(built.get() <= 27, "built {} rows", built.get());
        }
        assert!(b.capture_frame().plain_text().contains("line 11"));
        b.send_key(key(KeyCode::End)).unwrap();
        assert!(b.capture_frame().plain_text().contains("line 299"));
        assert_eq!(focused_key_str(&b).as_deref(), Some("r10"));
        b.send_key(key(KeyCode::Enter)).unwrap();
        b.send_key(key(KeyCode::Up)).unwrap();
        assert!(b.capture_frame().plain_text().contains("line 296"));
        assert_eq!(b.state(), &[Key::from("r10")]);
        b.send_key(key(KeyCode::Home)).unwrap();
        assert_eq!(focused_key_str(&b).as_deref(), Some("r0"));
        b.send_key(key(KeyCode::Up)).unwrap();
        assert!(b.capture_frame().plain_text().contains("R0"));
    }
}

#[test]
fn a_group_without_interactive_rows_leaves_the_transcript_scrollable() {
    let mut b = TestBackend::new_with_app(
        App::new().focus_policy(FocusPolicy::Auto),
        VirtualRows::Transcript,
        (),
    );
    b.send_key(key(KeyCode::Tab)).unwrap();
    assert_eq!(focused_key_str(&b).as_deref(), Some("log"));
    b.send_key(key(KeyCode::Down)).unwrap();
    assert!(b.capture_frame().plain_text().contains("Line 3"));
    assert!(b.rect_of_key(&Key::from("line19")).is_none());
}

struct MacroGroupApp;

impl Component for MacroGroupApp {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _: &()) -> Self::State {}

    fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _: &Context<Self>) -> Element {
        let rsx_row = rsx! {
            HStack {
                height: Length::Px(1),
                focus_group: FocusGroup::horizontal(),
                Button {
                    label: "Rsx1",
                    key: "rsx-1",
                },
                Button {
                    label: "Rsx2",
                    key: "rsx-2",
                },
            }
        };
        let ui_row = ui! {
            HStack::new().height(Length::Px(1)) => {
                Button::new("Ui1").key("ui-1"),
                Button::new("Ui2").key("ui-2"),
            }
        }
        .focus_group(FocusGroup::horizontal());

        VStack::new()
            .child(rsx_row)
            .child(ui_row)
            .focus_group(FocusGroup::vertical())
    }
}

#[test]
fn rsx_and_ui_macros_support_focus_group() {
    let mut backend = TestBackend::new_with_app(
        App::new().focus_policy(FocusPolicy::Auto),
        MacroGroupApp,
        (),
    );
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 6,
    });
    backend.render();

    assert_eq!(focused_key_str(&backend).as_deref(), Some("rsx-1"));
    backend.send_key(key(KeyCode::Right)).unwrap();
    assert_eq!(focused_key_str(&backend).as_deref(), Some("rsx-2"));
    backend.send_key(key(KeyCode::Down)).unwrap();
    assert_eq!(focused_key_str(&backend).as_deref(), Some("ui-1"));
    backend.send_key(key(KeyCode::Right)).unwrap();
    assert_eq!(focused_key_str(&backend).as_deref(), Some("ui-2"));
}

#[test]
fn only_the_navigating_group_reports_its_direct_destination() {
    use tui_lipan::core::event::{MouseButton, MouseKind};
    let mut backend = TestBackend::new_with_app(
        App::new().focus_policy(FocusPolicy::Auto),
        TabLayoutApp { shared_keys: false },
        (),
    );
    backend.render();
    for code in [
        KeyCode::Tab,
        KeyCode::Down,
        KeyCode::Right,
        KeyCode::Right,
        KeyCode::Home,
        KeyCode::End,
    ] {
        backend.send_key(key(code)).unwrap();
    }
    assert_eq!(focused_key_str(&backend).as_deref(), Some("r2b"));
    for kind in [
        MouseKind::Down(MouseButton::Left),
        MouseKind::Up(MouseButton::Left),
    ] {
        backend
            .send_mouse(MouseEvent {
                kind,
                x: 1,
                y: 2,
                mods: KeyMods::NONE,
            })
            .unwrap();
    }
    assert_eq!(focused_key_str(&backend).as_deref(), Some("r2a"));
    backend.send_key(key(KeyCode::Up)).unwrap(); // unkeyed first row
    assert_eq!(
        backend.state().moves,
        ["tools", "r2b", "r2a", "r2b"].map(Key::from)
    );
}
