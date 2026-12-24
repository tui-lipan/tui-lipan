use super::*;

fn describe(name: &str) -> Value {
    report(true, &[name.into()]).unwrap_or_else(|failure| panic!("{name}: {}", failure.message))
}

fn member<'a>(widget: &'a Value, group: &str, name: &str) -> &'a Value {
    let entries = widget[group].as_array().expect("group is listed");
    entries
        .iter()
        .find(|entry| entry["name"] == name)
        .unwrap_or_else(|| panic!("{group} lists {name}"))
}

#[test]
fn every_indexed_widget_has_an_api_and_a_guide() {
    let catalog = Catalog::load();
    let list = catalog.list();
    let widgets = list["widgets"].as_array().unwrap();
    assert_eq!(
        widgets.len(),
        catalog.api["widgets"].as_object().unwrap().len()
    );
    for row in widgets {
        let name = str(&row["name"]);
        assert!(!str(&row["description"]).is_empty(), "{name}");
        let widget = &describe(name)["widget"];
        assert!(widget["constructors"].is_array(), "{name}");

        // A renamed heading would silently lose the guide's descriptions.
        let link = str(&catalog.api["widgets"][name]["guide"]);
        let section = docs::section(name, link);
        assert!(
            !link.starts_with("widgets/")
                || !section.properties.is_empty()
                || !section.snippets.is_empty(),
            "{name}: nothing found at {link}"
        );
    }
}

#[test]
fn builders_carry_guide_text_defaults_payloads_and_gates() {
    let report = describe("TextArea");
    let widget = &report["widget"];
    let wrap = member(widget, "properties", "wrap");
    assert_eq!(wrap["parameters"][0]["type"], "bool");
    assert_eq!(wrap["default"], "true");
    assert!(str(&wrap["description"]).starts_with("Word wrap"));

    let change = member(widget, "callbacks", "on_change");
    assert_eq!(change["payload"], "TextAreaEvent");
    let fields = widget["types"]["TextAreaEvent"]["fields"]
        .as_array()
        .unwrap();
    assert!(fields.contains(&json!("value: Arc<str>")), "{fields:?}");

    let graphics = describe("DiffView");
    assert_eq!(graphics["widget"]["features"], json!(["diff-view"]));
    // StateDiagram shares a guide section whose table prefixes each owner.
    let state = describe("StateDiagram");
    let theme = member(&state["widget"], "properties", "theme");
    assert!(str(&theme["description"]).contains("fork/join"));
}

#[test]
fn lookup_ignores_spelling_and_failures_name_the_next_step() {
    for query in ["text-area", "TEXT_AREA", "tui_lipan::TextArea"] {
        assert_eq!(describe(query)["widget"]["name"], "TextArea", "{query}");
    }
    let split = report(true, &["file".into(), "tree".into()]);
    assert_eq!(split.ok().unwrap()["widget"]["name"], "FileTree");
    assert_eq!(describe("table row")["type"]["used_by"], json!(["Table"]));

    for (query, expected) in [
        ("Tabel", "Table"),
        ("TextAera", "TextArea"),
        ("dropdown", "Select"),
    ] {
        let failure = report(true, &[query.into()]).err().unwrap();
        assert_eq!(failure.code, "unknown_widget");
        assert!(
            failure.suggestions.iter().any(|name| name == expected),
            "{query}: {:?}",
            failure.suggestions
        );
    }
    for (describe, args) in [
        (true, vec![]),
        (true, vec!["--yaml"]),
        (false, vec!["Button"]),
    ] {
        let args: Vec<_> = args.into_iter().map(OsString::from).collect();
        assert_eq!(report(describe, &args).err().unwrap().code, "usage");
    }
}

#[test]
fn readable_output_shows_the_same_members() {
    let text = text::render(&describe("Terminal"));
    for expected in [
        "use tui_lipan::prelude::Terminal;",
        "Needs   [feature terminal]",
        "\nCallbacks\n",
        "cargo run --example",
    ] {
        assert!(text.contains(expected), "missing {expected}");
    }
}
