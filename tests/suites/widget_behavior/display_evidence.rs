//! Update evidence for Display (Read-Only) and Diagram widgets.

use std::cell::RefCell;
use std::rc::Rc;

use tui_lipan::prelude::*;
use tui_lipan::{
    AutomationOptions, AutomationSession, AutomationStep, ClassRelation, ErEntity, GanttDate,
    GanttSpec, Selector, SemanticRole, SequenceItemEvent, SequenceItemPath,
};

struct Staged {
    build: Rc<dyn Fn(u8) -> Element>,
    initial: u8,
}

impl Component for Staged {
    type Properties = ();
    type Message = ();
    type State = u8;

    fn create_state(&self, _: &()) -> Self::State {
        self.initial
    }

    fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        if let KeyCode::Char(ch) = key.code
            && let Some(digit) = ch.to_digit(10)
        {
            ctx.state = digit as u8;
            return KeyUpdate::handled(Update::full());
        }
        KeyUpdate::unhandled(Update::none())
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        (self.build)(ctx.state)
            .key("subject")
            .automation_id("subject")
    }
}

fn mount_staged(
    build: Rc<dyn Fn(u8) -> Element>,
    initial: u8,
    w: u16,
    h: u16,
) -> AutomationSession<Staged> {
    AutomationSession::new(
        Staged { build, initial },
        AutomationOptions::default().viewport(w, h),
    )
    .unwrap()
}

fn switch_stage(session: &mut AutomationSession<Staged>, stage: u8) {
    session
        .execute(AutomationStep::type_text(stage.to_string()))
        .unwrap();
}

fn assert_matches_fresh(live: &AutomationSession<Staged>, fresh: &AutomationSession<Staged>) {
    let a = live.snapshot();
    let b = fresh.snapshot();
    assert_eq!(a.frame.viewport, b.frame.viewport);
    assert_eq!(a.frame.plain_text(), b.frame.plain_text());
    for (i, (actual, expected)) in a.frame.cells.iter().zip(&b.frame.cells).enumerate() {
        assert_eq!(actual, expected, "cell {i}");
    }
    assert_eq!(a.semantics.root, b.semantics.root);
}

fn image_node(session: &AutomationSession<Staged>) -> &tui_lipan::SemanticNode {
    session
        .snapshot()
        .semantics
        .nodes()
        .find(|n| n.role == SemanticRole::Image)
        .expect("expected Image semantic node")
}

fn image_text(session: &AutomationSession<Staged>) -> &str {
    image_node(session)
        .value
        .as_ref()
        .and_then(|v| v.text.as_deref())
        .unwrap_or("")
}

#[cfg(feature = "qr-code")]
#[test]
fn qr_code_payload_change_matches_fresh_mount_and_toggles_fallback() {
    let short_payload = "short-token";
    let grown_payload = "https://tui-lipan.dev/device/login?code=UPDATED-PAYLOAD-GROWS-VERSION";
    let oversized_for_budget = "x".repeat(260);

    let short_size = QrCode::new(short_payload).size().expect("short encodes");
    let grown_size = QrCode::new(grown_payload).size().expect("grown encodes");
    let huge_size = QrCode::new(oversized_for_budget.clone())
        .size()
        .expect("huge encodes");
    assert!(grown_size.0 > short_size.0, "expected QR version growth");
    assert!(
        huge_size.0 > grown_size.0,
        "expected budget overflow payload to exceed grown footprint"
    );

    let budget = grown_size;
    let build: Rc<dyn Fn(u8) -> Element> = Rc::new(move |stage| {
        let payload = match stage {
            0 => short_payload.to_owned(),
            1 => grown_payload.to_owned(),
            _ => oversized_for_budget.clone(),
        };
        QrCode::new(payload)
            .fit_within(budget)
            .fallback(Text::new("scan unavailable"))
            .into()
    });

    let (vw, vh) = (budget.0 + 4, budget.1 + 4);
    let mut live = mount_staged(build.clone(), 0, vw, vh);
    let initial_frame = live.snapshot().frame.plain_text();
    assert!(initial_frame.contains('█'));
    assert_eq!(image_node(&live).name.as_deref(), Some("QR code"));
    assert!(
        !live
            .snapshot()
            .semantics
            .nodes()
            .any(|n| n.name.as_deref().is_some_and(|s| s.contains(short_payload)))
    );

    switch_stage(&mut live, 1);
    let fresh_grown = mount_staged(build.clone(), 1, vw, vh);
    assert_ne!(live.snapshot().frame.plain_text(), initial_frame);
    assert_matches_fresh(&live, &fresh_grown);
    assert_eq!(image_node(&live).name.as_deref(), Some("QR code"));
    assert!(
        !live
            .snapshot()
            .semantics
            .nodes()
            .any(|n| n.name.as_deref().is_some_and(|s| s.contains("UPDATED")))
    );

    switch_stage(&mut live, 2);
    let fresh_fallback = mount_staged(build.clone(), 2, vw, vh);
    assert!(
        live.snapshot()
            .frame
            .plain_text()
            .contains("scan unavailable")
    );
    assert!(!live.snapshot().frame.plain_text().contains('█'));
    assert_matches_fresh(&live, &fresh_fallback);

    switch_stage(&mut live, 0);
    let fresh_short = mount_staged(build, 0, vw, vh);
    assert_matches_fresh(&live, &fresh_short);
}

#[test]
fn sequence_diagram_replacing_participants_updates_layout_semantics_and_focus() {
    let activations = Rc::new(RefCell::new(Vec::<SequenceItemEvent>::new()));
    let record = {
        let out = activations.clone();
        Callback::new(move |ev| out.borrow_mut().push(ev))
    };

    let build: Rc<dyn Fn(u8) -> Element> = Rc::new(move |stage| {
        let diagram = if stage == 0 {
            SequenceDiagram::new()
                .participant("Alice")
                .participant("Bob")
                .message(SequenceMessage::sync("Alice", "Bob", "ping"))
                .message(SequenceMessage::reply("Bob", "Alice", "pong"))
        } else {
            SequenceDiagram::new()
                .participant("Client")
                .participant("Gateway")
                .participant("Store")
                .message(SequenceMessage::sync("Client", "Store", "commit"))
        };
        diagram
            .item_focus_style(Style::new().bg(Color::Blue))
            .on_item_activate(record.clone())
            .into()
    });

    let mut live = mount_staged(build.clone(), 0, 72, 24);
    live.execute(AutomationStep::focus(Selector::id("subject")))
        .unwrap();
    // Move focus onto the second message, which no longer exists after replacement.
    live.execute(AutomationStep::key(KeyEvent::new(
        KeyCode::Down,
        KeyMods::NONE,
    )))
    .unwrap();
    live.execute(AutomationStep::key(KeyEvent::new(
        KeyCode::Down,
        KeyMods::NONE,
    )))
    .unwrap();
    assert!(image_text(&live).contains("pong"));

    switch_stage(&mut live, 1);

    let mut fresh = mount_staged(build, 1, 72, 24);
    fresh
        .execute(AutomationStep::focus(Selector::id("subject")))
        .unwrap();
    assert_matches_fresh(&live, &fresh);

    let text = live.snapshot().frame.plain_text();
    assert!(!text.contains("Alice") && !text.contains("Bob") && !text.contains("pong"));
    assert!(
        text.contains("Client")
            && text.contains("Gateway")
            && text.contains("Store")
            && text.contains("commit")
    );

    live.execute(AutomationStep::key(KeyEvent::new(
        KeyCode::Enter,
        KeyMods::NONE,
    )))
    .unwrap();
    assert_eq!(activations.borrow().len(), 1);
    assert_eq!(
        activations.borrow()[0].path,
        SequenceItemPath::Participant(0)
    );
    assert_eq!(activations.borrow()[0].label.as_ref(), "Client");
}

#[test]
fn class_diagram_replacing_relations_updates_layout_and_semantics() {
    let build: Rc<dyn Fn(u8) -> Element> = Rc::new(|stage| {
        let base = ClassDiagram::new()
            .class("Order")
            .class("LineItem")
            .class("Audit");
        if stage == 0 {
            base.add_relation(
                ClassRelation::new("Order", "LineItem", ClassRelationKind::Composition)
                    .multiplicity_from("1")
                    .multiplicity_to("1..*")
                    .label("contains"),
            )
            .into()
        } else {
            base.add_relation(
                ClassRelation::new("Order", "Audit", ClassRelationKind::Dependency).label("logs"),
            )
            .add_relation(
                ClassRelation::new("LineItem", "Order", ClassRelationKind::Association)
                    .multiplicity_to("1")
                    .label("parent"),
            )
            .into()
        }
    });

    let mut live = mount_staged(build.clone(), 0, 72, 24);
    assert!(live.snapshot().frame.plain_text().contains("contains"));
    assert!(image_text(&live).contains("Composition Order [1] → LineItem [1..*] (contains)"));

    switch_stage(&mut live, 1);
    let fresh = mount_staged(build, 1, 72, 24);
    assert_matches_fresh(&live, &fresh);

    let text = live.snapshot().frame.plain_text();
    assert!(!text.contains("contains"));
    assert!(text.contains("logs") && text.contains("parent"));

    let summary = image_text(&live);
    assert!(!summary.contains("contains"));
    assert!(summary.contains("Order → Audit") && summary.contains("LineItem → Order"));
}

#[test]
fn er_diagram_editing_cardinality_updates_glyphs_and_semantics() {
    let build: Rc<dyn Fn(u8) -> Element> = Rc::new(|stage| {
        let base = ErDiagram::new().entities([ErEntity::new("User"), ErEntity::new("Session")]);
        if stage == 0 {
            base.relation(
                "User",
                "Session",
                ErCardinality::ExactlyOne,
                ErCardinality::ZeroOrMore,
                Some("owns".into()),
            )
            .into()
        } else {
            base.relation(
                "User",
                "Session",
                ErCardinality::ZeroOrOne,
                ErCardinality::OneOrMore,
                Some("tracks".into()),
            )
            .into()
        }
    });

    let mut live = mount_staged(build.clone(), 0, 72, 20);
    let before_text = live.snapshot().frame.plain_text();
    assert!(before_text.contains("||") && before_text.contains("}o"));
    assert!(image_text(&live).contains("exactly one User → zero or more Session (owns)"));

    switch_stage(&mut live, 1);
    let fresh = mount_staged(build, 1, 72, 20);
    assert_matches_fresh(&live, &fresh);

    let after_text = live.snapshot().frame.plain_text();
    assert!(after_text.contains("o|") && after_text.contains("}|"));
    assert!(!after_text.contains("||") && !after_text.contains("}o"));
    assert!(!after_text.contains("owns") && after_text.contains("tracks"));
    assert!(image_text(&live).contains("zero or one User → one or more Session (tracks)"));
}

#[test]
fn gantt_diagram_changing_dates_updates_timeline_and_recovers_from_invalid() {
    let build: Rc<dyn Fn(u8) -> Element> = Rc::new(|stage| {
        let spec = match stage {
            0 => GanttSpec::new().section(
                GanttSection::new("Plan")
                    .task(
                        GanttTask::new("Design")
                            .id("design")
                            .start_date(GanttDate::new(2026, 1, 1))
                            .duration_days(3),
                    )
                    .task(GanttTask::new("Build").after("design").duration_days(2)),
            ),
            1 => GanttSpec::new().section(
                GanttSection::new("Plan")
                    .task(
                        GanttTask::new("Design")
                            .id("design")
                            .start_date(GanttDate::new(2026, 2, 10))
                            .duration_days(5),
                    )
                    .task(GanttTask::new("Build").after("design").duration_days(4)),
            ),
            _ => GanttSpec::new().section(
                GanttSection::new("Plan").task(
                    GanttTask::new("Design")
                        .id("design")
                        .start_date(GanttDate::new(2026, 2, 30))
                        .duration_days(2),
                ),
            ),
        };
        GanttDiagram::new().spec(spec).into()
    });

    let mut live = mount_staged(build.clone(), 0, 72, 16);
    assert!(
        live.snapshot()
            .frame
            .plain_text()
            .contains("2026-01-01 → 2026-01-05")
    );
    assert!(!image_node(&live).invalid);

    switch_stage(&mut live, 1);
    let fresh_shifted = mount_staged(build.clone(), 1, 72, 16);
    assert_matches_fresh(&live, &fresh_shifted);
    let shifted_text = live.snapshot().frame.plain_text();
    assert!(!shifted_text.contains("2026-01-01"));
    assert!(shifted_text.contains("2026-02-10 → 2026-02-18"));
    assert!(!image_node(&live).invalid);

    switch_stage(&mut live, 2);
    assert!(live.snapshot().frame.plain_text().contains("2026-02-30"));
    assert!(image_node(&live).invalid);

    switch_stage(&mut live, 1);
    assert_matches_fresh(&live, &fresh_shifted);
    assert!(!image_node(&live).invalid);
}
