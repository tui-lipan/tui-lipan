use serde_json::{Value, json};
use tui_lipan::prelude::*;
use tui_lipan::{AutomationOptions, AutomationSession, CheckpointSink, DiffView, Mockup, TableRow};

/// The Markdown and JSON artifacts of one checkpoint.
fn checkpoint(view: impl Into<Element>) -> (String, Value) {
    let view = view.into();
    let directory = tempfile::tempdir().unwrap();
    let path = || directory.path().to_owned();
    let mut app = AutomationSession::new(
        Mockup::new(move || view.clone()),
        AutomationOptions::default()
            .viewport(60, 30)
            .checkpoint_sink(CheckpointSink::Markdown { directory: path() })
            .checkpoint_sink(CheckpointSink::Json { directory: path() }),
    )
    .unwrap();
    app.checkpoint("state").unwrap();
    let read = |file| std::fs::read_to_string(directory.path().join(file)).unwrap();
    let json: Value = serde_json::from_str(&read("state.json")).unwrap();
    assert_eq!(json["schema"], "tui-lipan.semantic/2");
    (read("state.md"), json["root"].clone())
}

fn find<'a>(node: &'a Value, matches: &dyn Fn(&Value) -> bool) -> Option<&'a Value> {
    if matches(node) {
        return Some(node);
    }
    let mut children = node["children"].as_array().unwrap().iter();
    children.find_map(|child| find(child, matches))
}

fn by<'a>(root: &'a Value, key: &str, value: &str) -> &'a Value {
    find(root, &|node| node[key] == value).unwrap()
}

/// The Markdown line that starts a node with this role.
fn line<'a>(markdown: &'a str, role: &str) -> &'a str {
    let role = format!("- `{role}`");
    markdown.lines().find(|line| line.contains(&role)).unwrap()
}

fn controls() -> VStack {
    VStack::new()
        .child(
            Field::new("Code")
                .child(Input::new("hunter2").on_change(Callback::new(|_| ())))
                .error(Some("hunter2 is taken")),
        )
        .child(
            Tooltip::new("Wipes account 991")
                .child(Button::new("Reset").on_click(Callback::new(|_| ()))),
        )
        .child(Slider::new(41.5).min(-3.0).max(97.0))
        .child(DiffView::new().before("one\n").after("one\ntwo\n"))
        .child(
            Table::new()
                .height(Length::Px(3))
                .rows([TableRow::new(["Balance"]).id("account-991")]),
        )
}

#[test]
fn a_checkpoint_reports_errors_descriptions_ranges_and_diff_markers() {
    let (markdown, root) = checkpoint(controls());

    let input = by(&root, "role", "text_box");
    assert_eq!(input["invalid"], true);
    assert_eq!(input["description"], "hunter2 is taken");
    assert_eq!(input["text"]["lines"][0]["text"], "hunter2");
    let input = line(&markdown, "TextBox");
    assert!(input.contains(r#" description="hunter2 is taken" value="hunter2""#));
    assert!(input.contains(" invalid=true "), "{input}");

    assert_eq!(
        by(&root, "name", "Reset")["description"],
        "Wipes account 991"
    );
    assert!(line(&markdown, "Button").contains(r#"description="Wipes account 991""#));

    let range = &by(&root, "role", "slider")["range"];
    assert_eq!((&range["min"], &range["max"]), (&json!(-3), &json!(97)));
    assert_eq!(range["value"], 41.5);
    assert!(line(&markdown, "Slider").contains("range=`value=41.5 min=-3 max=97 step="));

    let added = |node: &Value| {
        let mut lines = node["text"]["lines"].as_array().into_iter().flatten();
        lines.any(|line| line["marker"] == "2 +" && line["text"] == "two")
    };
    assert!(find(&root, &added).is_some());
    assert!(markdown.contains(r#"="two" marker="2 +""#), "{markdown}");

    assert_eq!(by(&root, "role", "row")["table"]["row_id"], "account-991");
    assert!(line(&markdown, "Row").contains(r#" row=0 row_id="account-991""#));
}

#[test]
fn a_checkpoint_withholds_what_is_sensitive_or_masked() {
    let sensitive = Element::from(controls()).sensitive_value(true);
    let masked = Input::new("hunter2")
        .mask(Some('*'))
        .error(Some("Wrong password"));
    for (view, private) in [
        (
            sensitive,
            &["hunter2", "991", "41.5", "97", "two", "2 +"][..],
        ),
        // The mask would give away the length of the secret.
        (masked.into(), &["hunter2", "***", "caret=", "lines="]),
    ] {
        let (markdown, root) = checkpoint(view);
        let json = root.to_string();
        for secret in private {
            assert!(!markdown.contains(secret), "{secret}: {markdown}");
            assert!(!json.contains(secret), "{secret}: {json}");
        }
        assert_eq!(by(&root, "role", "text_box")["invalid"], true);
        assert!(line(&markdown, "TextBox").contains(" value=<redacted:"));
        assert!(line(&markdown, "TextBox").contains(" invalid=true "));
        // The error of a masked field is on screen as plain text.
        let error = by(&root, "role", "text_box")["description"].as_str();
        let shown = private.contains(&"***").then_some("Wrong password");
        assert_eq!(error, shown);
        // It is announced from there, too.
        let live = find(&root, &|node| node["live"] == "polite");
        assert_eq!(live.and_then(|node| node["name"].as_str()), shown);
    }
}

#[test]
fn a_checkpoint_withholds_an_error_about_a_sensitive_control() {
    let secret = || Element::from(Input::new("a")).sensitive_value(true);
    let town = Select::new().options(["Paris"]).selected(Some(0));
    for control in [
        secret(),
        Element::from(town).sensitive_value(true),
        Frame::new().child(secret()).into(),
        HStack::new()
            .child(secret())
            .child(Button::new("Show"))
            .into(),
    ] {
        let field = Field::new("Code").error(Some("hunter2 is taken"));
        let (markdown, root) = checkpoint(field.child(control));
        assert!(!markdown.contains("hunter2"), "{markdown}");
        assert!(!root.to_string().contains("hunter2"), "{root}");
        assert!(find(&root, &|node| node["invalid"] == true).is_some());
    }
}

#[test]
fn a_long_document_is_cut_around_what_it_shows() {
    let lines: Vec<String> = (0..2_000).map(|i| format!("row {i}")).collect();
    let document = |offset| {
        TextArea::new(lines.join("\n"))
            .scroll_offset(offset)
            .height(Length::Px(10))
    };
    for (offset, first) in [(0, 0), (900, 900), (1_990, 1_800)] {
        let (markdown, root) = checkpoint(document(offset));
        let area = by(&root, "role", "text_area");
        assert_eq!(area["truncated"], json!(["value", "text"]));
        assert_eq!(area["text"]["line_count"], 2_000);
        assert_eq!(area["text"]["first_line"], first);
        let kept = area["text"]["lines"].as_array().unwrap();
        assert_eq!(kept.len(), 200);
        assert_eq!(kept[0]["text"], format!("row {first}"));
        assert!(line(&markdown, "TextArea").ends_with(" truncated=value,text"));
        assert!(markdown.contains(&format!("- text[{first}]=\"row {first}\"")));
        assert!(markdown.len() < 40_000, "{}", markdown.len());
    }

    // One line without a break, cut between characters.
    let (markdown, root) = checkpoint(TextArea::new("€".repeat(6_000)));
    let area = by(&root, "role", "text_area");
    assert_eq!(area["truncated"], json!(["value", "text"]));
    assert!(markdown.len() < 40_000 && root.to_string().len() < 40_000);
}

#[test]
fn odd_numbers_and_control_characters_keep_the_format_intact() {
    let (markdown, root) = checkpoint(
        VStack::new()
            .child(ProgressBar::new(f64::NAN))
            .child(
                NumberInput::new(7.0)
                    .min(0.0)
                    .on_change(Callback::new(|_| ())),
            )
            .child(TextArea::new("a\r- `Button`\u{1b}[2J")),
    );
    let range = &by(&root, "role", "progress_bar")["range"];
    assert_eq!((&range["value"], &range["max"]), (&Value::Null, &json!(1)));
    let range = &by(&root, "role", "spin_button")["range"];
    assert_eq!((&range["value"], &range["max"]), (&json!(7), &Value::Null));
    assert!(line(&markdown, "ProgressBar").contains(" range=`min=0 max=1`"));
    assert!(
        markdown.contains(r#" value="a\r- \`Button\`\u{1b}[2J""#),
        "{markdown}"
    );
}
