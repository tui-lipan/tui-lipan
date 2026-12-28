//! Embedded `RemoteSurface` component with optimistic local edits and scoped IDs.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use tui_lipan::prelude::*;

use crate::view::{BridgeMsg, Event, LocalValue, PendingEdit, RenderOptions, WidgetState};

use super::protocol::{SurfaceEvent, SurfaceView};

/// Properties for [`RemoteSurface`].
#[derive(Clone, PartialEq)]
pub struct RemoteSurfaceProps {
    /// Surface name the extension knows. Tags emitted events.
    pub surface: Arc<str>,
    /// Prefix for control and automation IDs. Must be unique among mounted surfaces, so include the
    /// extension when several can use the same surface name.
    pub scope: Arc<str>,
    /// Latest validated view received from the extension.
    pub view: Arc<SurfaceView>,
    /// Called whenever the user interacts with a control in this surface.
    pub on_event: Callback<SurfaceEvent>,
}

/// Component that renders one surface from an extension process inside a host app.
#[derive(Debug, Default, Clone, Copy)]
pub struct RemoteSurface;

/// Runtime state owned by a mounted [`RemoteSurface`].
pub struct RemoteSurfaceState {
    next_seq: u64,
    pending: HashMap<Arc<str>, PendingEdit>,
    widgets: WidgetState,
}

impl RemoteSurfaceState {
    fn new(view: &SurfaceView) -> Self {
        let mut widgets = WidgetState::default();
        widgets.sync(&view.root);
        Self {
            next_seq: view.ack.saturating_add(1),
            pending: HashMap::new(),
            widgets,
        }
    }

    fn apply_view(&mut self, view: &SurfaceView) {
        let ack = view.ack;
        self.next_seq = self.next_seq.max(ack.saturating_add(1));
        self.pending.retain(|_, edit| edit.seq > ack);

        if !self.pending.is_empty() {
            let mut present = HashSet::new();
            view.root.collect_control_ids(&mut present);
            self.pending.retain(|id, _| present.contains(id));
        }

        self.widgets
            .sync_with_pending(&view.root, Some(&self.pending));
    }

    fn record_optimistic(&mut self, seq: u64, event: &Event) -> bool {
        match event {
            Event::Press { .. } => false,
            Event::Change { id, value } | Event::Submit { id, value } => {
                self.pending.insert(
                    id.clone(),
                    PendingEdit {
                        seq,
                        value: Some(LocalValue::Text(value.clone())),
                    },
                );
                true
            }
            Event::Toggle { id, value } => {
                self.pending.insert(
                    id.clone(),
                    PendingEdit {
                        seq,
                        value: Some(LocalValue::Bool(*value)),
                    },
                );
                true
            }
            Event::Slide { id, value } => {
                self.pending.insert(
                    id.clone(),
                    PendingEdit {
                        seq,
                        value: Some(LocalValue::Float(*value)),
                    },
                );
                true
            }
            Event::Select { id, value } => {
                self.pending.insert(
                    id.clone(),
                    PendingEdit {
                        seq,
                        value: Some(LocalValue::Choice(Arc::from(value.as_str()))),
                    },
                );
                true
            }
            Event::Number { id, .. } => {
                self.pending
                    .insert(id.clone(), PendingEdit { seq, value: None });
                true
            }
        }
    }
}

impl Component for RemoteSurface {
    type Message = BridgeMsg;
    type Properties = RemoteSurfaceProps;
    type State = RemoteSurfaceState;

    fn create_state(&self, props: &Self::Properties) -> Self::State {
        RemoteSurfaceState::new(&props.view)
    }

    fn on_props_changed(
        &mut self,
        old_props: &Self::Properties,
        ctx: &mut Context<Self>,
    ) -> Update {
        if old_props.surface != ctx.props.surface || old_props.scope != ctx.props.scope {
            ctx.state.next_seq = ctx.props.view.ack.saturating_add(1);
            ctx.state.pending.clear();
            ctx.state.widgets = WidgetState::default();
            ctx.state.widgets.sync(&ctx.props.view.root);
        } else if !Arc::ptr_eq(&old_props.view, &ctx.props.view) && old_props.view != ctx.props.view
        {
            ctx.state.apply_view(&ctx.props.view);
        }
        Update::none()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let theme = ctx.theme_ref();
        let opts = RenderOptions {
            scope: Some(&ctx.props.scope),
            pending: Some(&ctx.state.pending),
            embedded: true,
        };
        ctx.props
            .view
            .root
            .element_with(ctx.link(), &ctx.state.widgets, &theme, &opts)
    }

    fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
        match msg {
            BridgeMsg::Peer(event) => {
                let seq = ctx.state.next_seq;
                ctx.state.next_seq += 1;
                let changed_locally = ctx.state.record_optimistic(seq, &event);
                ctx.props.on_event.emit(SurfaceEvent {
                    surface: ctx.props.surface.clone(),
                    seq,
                    event,
                });
                if changed_locally {
                    Update::render()
                } else {
                    Update::none()
                }
            }
            BridgeMsg::SelectToggle { id, open } => {
                ctx.state.widgets.set_select_open(id, open);
                Update::render()
            }
            BridgeMsg::NumberEdit { id, event } => {
                if let Some(peer_event) = ctx.state.widgets.apply_number(id, event) {
                    let seq = ctx.state.next_seq;
                    ctx.state.next_seq += 1;
                    ctx.state.record_optimistic(seq, &peer_event);
                    ctx.props.on_event.emit(SurfaceEvent {
                        surface: ctx.props.surface.clone(),
                        seq,
                        event: peer_event,
                    });
                }
                Update::render()
            }
            BridgeMsg::Ignore => Update::none(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use serde_json::{Value, json};
    use tui_lipan::KeyBinding;
    use tui_lipan::automation::{
        AutomationId, AutomationOptions, AutomationSession, AutomationStep, Selector,
        SemanticChecked,
    };

    use crate::view::Node;

    use super::*;

    fn make_view(ack: u64, root: Value) -> Arc<SurfaceView> {
        let node: Node = serde_json::from_value(root).expect("valid test node");
        node.validate().expect("node validates");
        Arc::new(SurfaceView { root: node, ack })
    }

    fn key_step(binding: &str) -> AutomationStep {
        let kb: KeyBinding = binding.parse().unwrap();
        let [event] = kb.key_events().unwrap()[..] else {
            panic!("expected single key");
        };
        AutomationStep::key(event)
    }

    struct SingleHost {
        initial: Arc<SurfaceView>,
        emitted: Rc<RefCell<Vec<SurfaceEvent>>>,
        next_view: Rc<RefCell<Option<Arc<SurfaceView>>>>,
    }

    enum SingleMsg {
        ApplyNext,
        Surface(SurfaceEvent),
    }

    impl Component for SingleHost {
        type Message = SingleMsg;
        type Properties = ();
        type State = Arc<SurfaceView>;

        fn create_state(&self, _: &()) -> Arc<SurfaceView> {
            self.initial.clone()
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            let link = ctx.link();
            VStack::new()
                .child(tui_lipan::child(
                    || RemoteSurface,
                    RemoteSurfaceProps {
                        surface: Arc::from("main"),
                        scope: Arc::from("main"),
                        view: ctx.state.clone(),
                        on_event: link.callback(SingleMsg::Surface),
                    },
                ))
                .child(
                    Button::new("PushView")
                        .on_click(link.callback(|_| SingleMsg::ApplyNext))
                        .automation_id(AutomationId::try_new("host/push").unwrap())
                        .semantic_name("PushView"),
                )
                .into()
        }

        fn update(&mut self, msg: SingleMsg, ctx: &mut Context<Self>) -> Update {
            match msg {
                SingleMsg::ApplyNext => {
                    if let Some(view) = self.next_view.borrow_mut().take() {
                        ctx.state = view;
                        return Update::render();
                    }
                    Update::none()
                }
                SingleMsg::Surface(ev) => {
                    self.emitted.borrow_mut().push(ev);
                    Update::none()
                }
            }
        }
    }

    fn frame_text<C: Component>(session: &AutomationSession<C>) -> String {
        let snap = session.snapshot();
        let mut text = String::new();
        for y in 0..snap.frame.height {
            if y > 0 {
                text.push('\n');
            }
            for run in snap.frame.row_runs(y) {
                text.push_str(&run.text);
            }
            text.truncate(text.trim_end_matches(' ').len());
        }
        text
    }

    fn find_control<'a, C: Component>(
        session: &'a AutomationSession<C>,
        id: &str,
    ) -> &'a tui_lipan::automation::SemanticNode {
        session
            .snapshot()
            .semantics
            .nodes()
            .find(|n| n.automation_id.as_ref().map(AsRef::as_ref) == Some(id))
            .unwrap_or_else(|| panic!("missing control {id}"))
    }

    #[test]
    fn typing_survives_stale_views_and_settles_when_ack_catches_up() {
        let input_node = |val: &str| {
            json!({
                "kind": "stack", "horizontal": false, "gap": 0, "padding": 0, "border": false,
                "children": [
                    {
                        "kind": "input", "id": "q", "label": "Query", "value": val,
                        "placeholder": "", "submit": false, "masked": false, "disabled": false
                    }
                ]
            })
        };
        let emitted = Rc::new(RefCell::new(Vec::new()));
        let next_view = Rc::new(RefCell::new(None));
        let host = SingleHost {
            initial: make_view(0, input_node("")),
            emitted: emitted.clone(),
            next_view: next_view.clone(),
        };
        let mut session =
            AutomationSession::new(host, AutomationOptions::default().viewport(40, 8)).unwrap();

        session
            .execute(AutomationStep::focus(Selector::id(
                AutomationId::try_new("main/q").unwrap(),
            )))
            .unwrap();
        session.execute(AutomationStep::type_text("ab")).unwrap();

        // Optimistic value rendered immediately before any extension reply.
        assert!(frame_text(&session).contains("ab"));
        assert_eq!(emitted.borrow().len(), 2);
        assert_eq!(emitted.borrow()[0].seq, 1);
        assert_eq!(emitted.borrow()[1].seq, 2);

        // Stale view with ack=1 and value="a" must NOT clobber "ab" or focus/caret.
        *next_view.borrow_mut() = Some(make_view(1, input_node("a")));
        session
            .execute(AutomationStep::click(Selector::id(
                AutomationId::try_new("host/push").unwrap(),
            )))
            .unwrap();
        assert!(frame_text(&session).contains("ab"));

        // Re-focus and type 'c' (seq=3) -> caret is preserved at end, producing "abc".
        session
            .execute(AutomationStep::focus(Selector::id(
                AutomationId::try_new("main/q").unwrap(),
            )))
            .unwrap();
        session.execute(AutomationStep::type_text("c")).unwrap();
        assert!(frame_text(&session).contains("abc"));
        assert_eq!(emitted.borrow().last().unwrap().seq, 3);

        // Now ack=3 arrives with extension's canonical value "ABC": extension wins.
        *next_view.borrow_mut() = Some(make_view(3, input_node("ABC")));
        session
            .execute(AutomationStep::click(Selector::id(
                AutomationId::try_new("host/push").unwrap(),
            )))
            .unwrap();
        assert!(frame_text(&session).contains("ABC"));
    }

    #[test]
    fn optimistic_edits_cover_all_controls_and_keep_select_popup_open() {
        let all_controls = |checked: bool,
                            slider: f64,
                            num: f64,
                            sel: &str,
                            rad: &str,
                            tab: &str| {
            json!({
                "kind": "stack", "horizontal": false, "gap": 0, "padding": 0, "border": false,
                "children": [
                    {"kind": "checkbox", "id": "chk", "label": "Check", "checked": checked, "disabled": false},
                    {"kind": "slider", "id": "sld", "label": "Gain", "value": slider, "min": 0.0, "max": 10.0, "step": 1.0, "disabled": false},
                    {"kind": "number", "id": "num", "label": "Qty", "value": num, "min": 0.0, "max": 10.0, "step": 1.0, "placeholder": "", "required": false, "disabled": false},
                    {"kind": "select", "id": "sel", "label": "Size", "options": ["S", "M", "L"], "selected": sel, "placeholder": "Pick", "disabled": false},
                    {"kind": "radio", "id": "rad", "label": "Mode", "options": ["Fast", "Safe"], "selected": rad, "horizontal": true, "disabled": false},
                    {"kind": "tabs", "id": "tab", "label": "Page", "items": ["One", "Two"], "selected": tab, "disabled": false}
                ]
            })
        };

        let emitted = Rc::new(RefCell::new(Vec::new()));
        let next_view = Rc::new(RefCell::new(None));
        let host = SingleHost {
            initial: make_view(0, all_controls(false, 2.0, 3.0, "S", "Fast", "One")),
            emitted: emitted.clone(),
            next_view: next_view.clone(),
        };
        let mut session =
            AutomationSession::new(host, AutomationOptions::default().viewport(50, 20)).unwrap();

        // Toggle checkbox (seq 1)
        session
            .execute(AutomationStep::click(Selector::id(
                AutomationId::try_new("main/chk").unwrap(),
            )))
            .unwrap();
        assert_eq!(
            find_control(&session, "main/chk").checked,
            Some(SemanticChecked::True)
        );

        // Step slider (seq 2)
        session
            .execute(AutomationStep::focus(Selector::id(
                AutomationId::try_new("main/sld").unwrap(),
            )))
            .unwrap();
        session.execute(key_step("right")).unwrap();
        assert_eq!(
            find_control(&session, "main/sld")
                .range
                .and_then(|r| r.value),
            Some(3.0)
        );

        // Step number (seq 3)
        session
            .execute(AutomationStep::focus(Selector::id(
                AutomationId::try_new("main/num").unwrap(),
            )))
            .unwrap();
        session.execute(key_step("up")).unwrap();
        assert_eq!(
            find_control(&session, "main/num")
                .range
                .and_then(|r| r.value),
            Some(4.0)
        );

        // Select radio (seq 4)
        session
            .execute(AutomationStep::focus(Selector::id(
                AutomationId::try_new("main/rad").unwrap(),
            )))
            .unwrap();
        session.execute(key_step("right")).unwrap();

        // Select tab (seq 5)
        session
            .execute(AutomationStep::focus(Selector::id(
                AutomationId::try_new("main/tab").unwrap(),
            )))
            .unwrap();
        session.execute(key_step("right")).unwrap();

        // Select dropdown option via closed-trigger arrow (seq 6: "S" -> "M")
        session
            .execute(AutomationStep::focus(Selector::id(
                AutomationId::try_new("main/sel").unwrap(),
            )))
            .unwrap();
        session.execute(key_step("down")).unwrap();
        assert_eq!(
            find_control(&session, "main/sel")
                .value
                .as_ref()
                .and_then(|v| v.text.as_deref()),
            Some("M")
        );

        // Push stale view ack=0 with all original values -> optimistic edits survive.
        *next_view.borrow_mut() = Some(make_view(
            0,
            all_controls(false, 2.0, 3.0, "S", "Fast", "One"),
        ));
        session
            .execute(AutomationStep::click(Selector::id(
                AutomationId::try_new("host/push").unwrap(),
            )))
            .unwrap();

        assert_eq!(
            find_control(&session, "main/chk").checked,
            Some(SemanticChecked::True)
        );
        assert_eq!(
            find_control(&session, "main/sld")
                .range
                .and_then(|r| r.value),
            Some(3.0)
        );
        assert_eq!(
            find_control(&session, "main/num")
                .range
                .and_then(|r| r.value),
            Some(4.0)
        );
        assert_eq!(
            find_control(&session, "main/sel")
                .value
                .as_ref()
                .and_then(|v| v.text.as_deref()),
            Some("M")
        );
        let tab_selected = find_control(&session, "main/tab")
            .children
            .iter()
            .find(|c| c.selected == Some(true))
            .and_then(|c| c.name.as_deref());
        assert_eq!(tab_selected, Some("Two"));
        let rad_selected = find_control(&session, "main/rad")
            .children
            .iter()
            .find(|c| c.selected == Some(true))
            .and_then(|c| c.name.as_deref());
        assert_eq!(rad_selected, Some("Safe"));

        let latest_seq = emitted.borrow().last().unwrap().seq;
        // Now ack catches up with extension overriding all controls: extension wins.
        *next_view.borrow_mut() = Some(make_view(
            latest_seq,
            all_controls(false, 7.0, 8.0, "L", "Fast", "One"),
        ));
        session
            .execute(AutomationStep::click(Selector::id(
                AutomationId::try_new("host/push").unwrap(),
            )))
            .unwrap();
        assert_eq!(
            find_control(&session, "main/chk").checked,
            Some(SemanticChecked::False)
        );
        assert_eq!(
            find_control(&session, "main/sld")
                .range
                .and_then(|r| r.value),
            Some(7.0)
        );
        assert_eq!(
            find_control(&session, "main/num")
                .range
                .and_then(|r| r.value),
            Some(8.0)
        );
        assert_eq!(
            find_control(&session, "main/sel")
                .value
                .as_ref()
                .and_then(|v| v.text.as_deref()),
            Some("L")
        );
        let tab_selected = find_control(&session, "main/tab")
            .children
            .iter()
            .find(|c| c.selected == Some(true))
            .and_then(|c| c.name.as_deref());
        assert_eq!(tab_selected, Some("One"));
        let rad_selected = find_control(&session, "main/rad")
            .children
            .iter()
            .find(|c| c.selected == Some(true))
            .and_then(|c| c.name.as_deref());
        assert_eq!(rad_selected, Some("Fast"));
    }

    #[test]
    fn focus_caret_and_open_popup_survive_unprompted_view_update() {
        let sel_view = |tick: u32| {
            json!({
                "kind": "stack", "horizontal": false, "gap": 0, "padding": 0, "border": false,
                "children": [
                    {"kind": "text", "value": format!("tick {tick}"), "bold": false, "color": null},
                    {"kind": "input", "id": "q", "label": "Query", "value": "", "placeholder": "", "submit": false, "masked": false, "disabled": false},
                    {"kind": "select", "id": "sel", "label": "Size", "options": ["S", "M", "L"], "selected": "S", "placeholder": "Pick", "disabled": false}
                ]
            })
        };

        struct KeyPushHost {
            views: Rc<RefCell<Vec<Arc<SurfaceView>>>>,
        }
        impl Component for KeyPushHost {
            type Message = ();
            type Properties = ();
            type State = Arc<SurfaceView>;

            fn create_state(&self, _: &()) -> Arc<SurfaceView> {
                self.views.borrow_mut().remove(0)
            }

            fn view(&self, ctx: &Context<Self>) -> Element {
                tui_lipan::child(
                    || RemoteSurface,
                    RemoteSurfaceProps {
                        surface: Arc::from("main"),
                        scope: Arc::from("main"),
                        view: ctx.state.clone(),
                        on_event: Callback::new(|_| {}),
                    },
                )
            }

            fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
                if key.code == KeyCode::F(2) {
                    let mut views = self.views.borrow_mut();
                    if !views.is_empty() {
                        ctx.state = views.remove(0);
                        return KeyUpdate::handled(Update::render());
                    }
                }
                KeyUpdate::unhandled(Update::none())
            }

            fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
                Update::none()
            }
        }

        let host = KeyPushHost {
            views: Rc::new(RefCell::new(vec![
                make_view(0, sel_view(1)),
                make_view(0, sel_view(2)),
                make_view(0, sel_view(3)),
            ])),
        };
        let mut session =
            AutomationSession::new(host, AutomationOptions::default().viewport(30, 12)).unwrap();

        // Focus input, type "ac", move caret left once (between 'a' and 'c'), then receive tick 2.
        session
            .execute(AutomationStep::focus(Selector::id(
                AutomationId::try_new("main/q").unwrap(),
            )))
            .unwrap();
        session.execute(AutomationStep::type_text("ac")).unwrap();
        session.execute(key_step("left")).unwrap();
        session.execute(key_step("f2")).unwrap();
        assert!(frame_text(&session).contains("tick 2"));
        assert!(find_control(&session, "main/q").focused);
        // Typing 'b' inserts at the preserved caret position -> "abc".
        session.execute(AutomationStep::type_text("b")).unwrap();
        assert!(frame_text(&session).contains("abc"));

        // Open select popup, then receive unprompted tick 3 -> popup stays open.
        session
            .execute(AutomationStep::click(Selector::id(
                AutomationId::try_new("main/sel").unwrap(),
            )))
            .unwrap();
        assert_eq!(find_control(&session, "main/sel").expanded, Some(true));
        session.execute(key_step("f2")).unwrap();
        assert!(frame_text(&session).contains("tick 3"));
        assert_eq!(find_control(&session, "main/sel").expanded, Some(true));
    }

    #[test]
    fn multiple_surfaces_with_same_control_ids_do_not_collide() {
        let card = |title: &str| {
            json!({
                "kind": "stack", "horizontal": false, "gap": 0, "padding": 0, "border": false,
                "children": [
                    {"kind": "text", "value": title, "bold": false, "color": null},
                    {"kind": "button", "id": "save", "label": "Save", "disabled": false}
                ]
            })
        };

        struct DualHost {
            alpha: Arc<SurfaceView>,
            beta: Arc<SurfaceView>,
            emitted: Rc<RefCell<Vec<SurfaceEvent>>>,
        }

        impl Component for DualHost {
            type Message = SurfaceEvent;
            type Properties = ();
            type State = ();

            fn create_state(&self, _: &()) {}

            fn view(&self, ctx: &Context<Self>) -> Element {
                let link = ctx.link();
                VStack::new()
                    .child(
                        tui_lipan::child(
                            || RemoteSurface,
                            RemoteSurfaceProps {
                                surface: Arc::from("sidebar"),
                                scope: Arc::from("alpha"),
                                view: self.alpha.clone(),
                                on_event: link.callback(|ev| ev),
                            },
                        )
                        .key("surface:alpha"),
                    )
                    .child(
                        tui_lipan::child(
                            || RemoteSurface,
                            RemoteSurfaceProps {
                                surface: Arc::from("sidebar"),
                                scope: Arc::from("beta"),
                                view: self.beta.clone(),
                                on_event: link.callback(|ev| ev),
                            },
                        )
                        .key("surface:beta"),
                    )
                    .into()
            }

            fn update(&mut self, msg: SurfaceEvent, _: &mut Context<Self>) -> Update {
                self.emitted.borrow_mut().push(msg);
                Update::none()
            }
        }

        let emitted = Rc::new(RefCell::new(Vec::new()));
        let host = DualHost {
            alpha: make_view(0, card("Alpha")),
            beta: make_view(0, card("Beta")),
            emitted: emitted.clone(),
        };
        let mut session =
            AutomationSession::new(host, AutomationOptions::default().viewport(30, 10)).unwrap();

        session
            .execute(AutomationStep::click(Selector::id(
                AutomationId::try_new("beta/save").unwrap(),
            )))
            .unwrap();
        session
            .execute(AutomationStep::click(Selector::id(
                AutomationId::try_new("alpha/save").unwrap(),
            )))
            .unwrap();

        let events = emitted.borrow();
        assert_eq!(events.len(), 2);
        // Each surface counts its own events, so two first events mean each got one click.
        assert!(
            events
                .iter()
                .all(|ev| ev.surface.as_ref() == "sidebar" && ev.seq == 1)
        );
    }

    #[test]
    fn surface_uses_natural_height_and_wraps_text_in_sidebar() {
        let view = make_view(
            0,
            json!({
                "kind": "stack", "horizontal": false, "gap": 0, "padding": 0, "border": false,
                "children": [
                    {"kind": "text", "value": "alpha beta gamma delta epsilon", "bold": false, "color": null}
                ]
            }),
        );

        struct SidebarHost(Arc<SurfaceView>);
        impl Component for SidebarHost {
            type Message = ();
            type Properties = ();
            type State = ();
            fn create_state(&self, _: &()) {}
            fn view(&self, _: &Context<Self>) -> Element {
                VStack::new()
                    .child(tui_lipan::child(
                        || RemoteSurface,
                        RemoteSurfaceProps {
                            surface: Arc::from("side"),
                            scope: Arc::from("side"),
                            view: self.0.clone(),
                            on_event: Callback::new(|_| {}),
                        },
                    ))
                    .child(
                        Button::new("Below")
                            .automation_id(AutomationId::try_new("host/below").unwrap())
                            .semantic_name("Below"),
                    )
                    .into()
            }
            fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
                Update::none()
            }
        }

        let session = AutomationSession::new(
            SidebarHost(view),
            AutomationOptions::default().viewport(14, 12),
        )
        .unwrap();

        let rendered = frame_text(&session);
        assert!(rendered.contains("alpha"));
        assert!(
            rendered.contains("epsilon"),
            "wrapped tail missing: {rendered:?}"
        );
        let below = find_control(&session, "host/below");
        assert!(
            below.clipped_bounds.y >= 2 && below.clipped_bounds.y < 6,
            "expected Below directly under wrapped text, got bounds {:?} in:\n{rendered}",
            below.clipped_bounds
        );
    }

    #[test]
    fn remount_at_nonzero_ack_preserves_typing_against_stale_views() {
        let input_node = |val: &str| {
            json!({
                "kind": "stack", "horizontal": false, "gap": 0, "padding": 0, "border": false,
                "children": [
                    {
                        "kind": "input", "id": "q", "label": "Query", "value": val,
                        "placeholder": "", "submit": false, "masked": false, "disabled": false
                    }
                ]
            })
        };
        let emitted = Rc::new(RefCell::new(Vec::new()));
        let next_view = Rc::new(RefCell::new(None));
        let host = SingleHost {
            initial: make_view(50, input_node("")),
            emitted: emitted.clone(),
            next_view: next_view.clone(),
        };
        let mut session =
            AutomationSession::new(host, AutomationOptions::default().viewport(40, 8)).unwrap();

        session
            .execute(AutomationStep::focus(Selector::id(
                AutomationId::try_new("main/q").unwrap(),
            )))
            .unwrap();
        session.execute(AutomationStep::type_text("hi")).unwrap();

        assert_eq!(emitted.borrow().len(), 2);
        assert_eq!(emitted.borrow()[0].seq, 51);
        assert_eq!(emitted.borrow()[1].seq, 52);

        // Stale view with ack=50 must not overwrite what the user typed after remount.
        *next_view.borrow_mut() = Some(make_view(50, input_node("")));
        session
            .execute(AutomationStep::click(Selector::id(
                AutomationId::try_new("host/push").unwrap(),
            )))
            .unwrap();
        assert!(frame_text(&session).contains("hi"));

        // Once ack catches up, the extension's value wins.
        *next_view.borrow_mut() = Some(make_view(52, input_node("HI")));
        session
            .execute(AutomationStep::click(Selector::id(
                AutomationId::try_new("host/push").unwrap(),
            )))
            .unwrap();
        assert!(frame_text(&session).contains("HI"));
    }
}
