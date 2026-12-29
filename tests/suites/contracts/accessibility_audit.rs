//! Integration contract tests for opt-in accessibility auditing via `TestBackend` and `SemanticTree`.

use tui_lipan::prelude::*;
use tui_lipan::{
    AccessibilityAuditOptions, AccessibilityFindingCode, AccessibilitySeverity, AutomationId,
    SemanticRole, TestBackend,
};

#[test]
fn accessible_form_and_containers_audit_clean_without_false_positives() {
    let app = Mockup::new(|| {
        Frame::new()
            .title("Settings")
            .child(
                ScrollView::new().child(
                    VStack::new()
                        .gap(1)
                        .child(
                            Field::new("Email")
                                .child(Input::new("ada@example.com").automation_id("email")),
                        )
                        .child(Input::new("").placeholder("Search").automation_id("search"))
                        .child(Checkbox::new(true).label("Notifications"))
                        .child(
                            Radio::new(["Light", "Dark"])
                                .selected(0)
                                .automation_id("theme"),
                        )
                        .child(
                            Select::new()
                                .options(["Low", "High"])
                                .placeholder("Priority")
                                .automation_id("priority"),
                        )
                        .child(
                            ComboBox::new()
                                .items(["Rust", "Zig"])
                                .placeholder("Language")
                                .automation_id("lang"),
                        )
                        .child(Slider::new(50.0).label("Volume").automation_id("volume"))
                        .child(Tabs::new().tab("General").tab("Advanced"))
                        .child(List::new().items([ListItem::new("Alpha"), ListItem::new("Beta")]))
                        .child(
                            HStack::new()
                                .gap(1)
                                .child(Button::new("Save").automation_id("save"))
                                // Disabled blank button should not trigger a naming false positive.
                                .child(Button::new("").disabled(true)),
                        ),
                ),
            )
            .into()
    });

    let mut backend = TestBackend::new_with_viewport(
        app,
        Rect {
            x: 0,
            y: 0,
            w: 80,
            h: 30,
        },
    );
    backend.render();

    let report = backend.audit_accessibility();
    assert!(report.is_clean(), "{report}");
}

#[test]
fn unnamed_controls_are_reported_with_stable_ids_and_fixed_by_field_or_name() {
    let broken = Mockup::new(|| {
        VStack::new()
            .child(Button::new("   ").automation_id("blank_btn"))
            .child(Input::new("").automation_id("bare_input"))
            .child(Checkbox::new(false).automation_id("bare_checkbox"))
            .into()
    });

    let mut backend = TestBackend::new(broken);
    backend.render();

    let first_tree = backend.semantics();
    let first_report = first_tree.audit_accessibility();
    assert_eq!(first_report.error_count(), 3, "{first_report}");

    let btn_id = AutomationId::new("blank_btn");
    let btn_finding = first_report
        .findings_for_automation_id(&btn_id)
        .next()
        .expect("expected finding for blank button");
    assert_eq!(
        btn_finding.code,
        AccessibilityFindingCode::UnnamedInteractiveControl
    );
    assert_eq!(btn_finding.severity, AccessibilitySeverity::Error);
    assert_eq!(btn_finding.node.role, SemanticRole::Button);

    // The reported SemanticNodeId resolves back in the tree and remains stable across renders.
    assert_eq!(
        first_tree
            .node(btn_finding.node.id)
            .and_then(|n| n.automation_id.as_ref()),
        Some(&btn_id)
    );
    backend.render();
    let second_report = backend.audit_accessibility();
    let second_btn = second_report
        .findings_for_automation_id(&btn_id)
        .next()
        .expect("finding should persist across render");
    assert_eq!(second_btn.node.id, btn_finding.node.id);

    // Wrapping/naming each control clears all findings.
    let fixed = Mockup::new(|| {
        VStack::new()
            .child(
                Element::from(Button::new("   "))
                    .semantic_name("Close")
                    .automation_id("blank_btn"),
            )
            .child(Field::new("Username").child(Input::new("").automation_id("bare_input")))
            .child(
                Checkbox::new(false)
                    .label("Remember me")
                    .automation_id("bare_checkbox"),
            )
            .into()
    });
    let mut fixed_backend = TestBackend::new(fixed);
    fixed_backend.render();
    let fixed_report = fixed_backend.audit_accessibility();
    assert!(fixed_report.is_clean(), "{fixed_report}");
}

#[test]
fn duplicate_automation_ids_link_all_conflicting_nodes() {
    let app = Mockup::new(|| {
        VStack::new()
            .child(Button::new("First").automation_id("dup_action"))
            .child(Button::new("Second").automation_id("dup_action"))
            .into()
    });

    let mut backend = TestBackend::new(app);
    backend.render();

    let tree = backend.semantics();
    let report = tree.audit_accessibility();
    let dup: Vec<_> = report
        .findings_for_code(AccessibilityFindingCode::DuplicateAutomationId)
        .collect();
    assert_eq!(dup.len(), 1, "{report}");
    assert_eq!(dup[0].related.len(), 1);
    assert_ne!(dup[0].node.id, dup[0].related[0].id);
    assert!(tree.node(dup[0].node.id).is_some());
    assert!(tree.node(dup[0].related[0].id).is_some());
}

#[test]
fn modal_focus_and_dialog_naming_rules_and_options_filtering() {
    struct ModalApp;

    impl Component for ModalApp {
        type Message = bool;
        type Properties = ();
        type State = bool;

        fn create_state(&self, _: &()) -> bool {
            false
        }

        fn update(&mut self, open: bool, ctx: &mut Context<Self>) -> Update {
            ctx.state = open;
            Update::render()
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            let mut stack =
                VStack::new().child(Button::new("Background").key("bg").automation_id("bg_btn"));
            if ctx.state {
                stack = stack.child(
                    Modal::new()
                        .auto_focus(false)
                        .child(Button::new("Confirm").automation_id("confirm_btn")),
                );
            }
            stack.into()
        }
    }

    let mut backend = TestBackend::new(ModalApp);
    backend.render();

    // Open modal with nothing focused: warns on UnnamedDialog and ModalWithoutFocus.
    backend.dispatch(true).unwrap();
    let report = backend.audit_accessibility();
    assert_eq!(
        report
            .findings_for_code(AccessibilityFindingCode::UnnamedDialog)
            .count(),
        1,
        "{report}"
    );
    assert_eq!(
        report
            .findings_for_code(AccessibilityFindingCode::ModalWithoutFocus)
            .count(),
        1,
        "{report}"
    );
    assert!(!report.has_errors(), "{report}");

    // Filtering options suppress warnings or specific codes cleanly.
    let errors_only =
        backend.audit_accessibility_with(&AccessibilityAuditOptions::new().errors_only());
    assert!(errors_only.is_clean(), "{errors_only}");

    // Force focus onto the background button behind the open modal: FocusOutsideActiveModal error.
    assert!(backend.focus_key(&Key::from("bg")));
    let behind_report = backend.audit_accessibility();
    let outside: Vec<_> = behind_report
        .findings_for_code(AccessibilityFindingCode::FocusOutsideActiveModal)
        .collect();
    assert_eq!(outside.len(), 1, "{behind_report}");
    assert_eq!(
        outside[0].node.automation_id,
        Some(AutomationId::new("bg_btn"))
    );
    assert_eq!(outside[0].related.len(), 1);
    assert_eq!(outside[0].related[0].role, SemanticRole::Dialog);
}

#[test]
fn custom_interactive_generic_leaf_warns_until_role_and_name_are_set() {
    let bare = Mockup::new(|| {
        CustomWidget::new(|_| {})
            .focusable(true)
            .automation_id("custom_leaf")
    });
    let mut backend = TestBackend::new(bare);
    backend.render();

    let report = backend.audit_accessibility();
    assert_eq!(
        report
            .findings_for_code(AccessibilityFindingCode::UnnamedInteractiveControl)
            .count(),
        1,
        "{report}"
    );
    assert_eq!(
        report
            .findings_for_code(AccessibilityFindingCode::InteractiveGenericRole)
            .count(),
        1,
        "{report}"
    );

    let labeled = Mockup::new(|| {
        CustomWidget::new(|_| {})
            .focusable(true)
            .semantic_role(SemanticRole::Button)
            .semantic_name("Trigger")
            .automation_id("custom_leaf")
    });
    let mut labeled_backend = TestBackend::new(labeled);
    labeled_backend.render();
    assert!(labeled_backend.audit_accessibility().is_clean());
}

#[test]
fn audit_reports_never_leak_sensitive_values_or_suppressed_error_text() {
    let app = Mockup::new(|| {
        VStack::new()
            .child(
                Input::new("hunter2-secret-value")
                    .mask(Some('*'))
                    .error(Some("hunter2-error-detail"))
                    .automation_id("secret_input"),
            )
            .child(
                Input::new("hunter2-sensitive-value")
                    .error(Some("hunter2-sensitive-error"))
                    .automation_id("vault_input")
                    .sensitive_value(true),
            )
            .into()
    });

    let mut backend = TestBackend::new(app);
    backend.render();
    let report = backend.audit_accessibility();

    // Both inputs are unnamed, so errors are produced, yet no secret text appears anywhere.
    assert_eq!(
        report
            .findings_for_code(AccessibilityFindingCode::UnnamedInteractiveControl)
            .count(),
        2,
        "{report}"
    );
    // Sensitive input must not trigger InvalidControlWithoutDescription even though error text is redacted.
    assert_eq!(
        report
            .findings_for_code(AccessibilityFindingCode::InvalidControlWithoutDescription)
            .count(),
        0,
        "{report}"
    );

    let rendered = format!("{report}{report:?}");
    assert!(
        !rendered.contains("hunter2"),
        "audit report leaked sensitive content: {rendered}"
    );
}
