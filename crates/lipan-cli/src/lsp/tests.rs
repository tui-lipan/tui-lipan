use super::catalog::Catalog;
use super::position;
use super::scan::{Entry, Symbol, entry_at, symbol_at};
use serde_json::json;

/// Split a sample at its `‸` cursor.
fn cursor(sample: &str) -> (String, usize) {
    let offset = sample.find('‸').expect("the sample has a cursor");
    (sample.replace('‸', ""), offset)
}

/// Describe the entry at the cursor as `parent word`, with `*` where
/// properties fit.
fn entry(sample: &str) -> Option<String> {
    let (text, offset) = cursor(sample);
    let catalog = Catalog::load();
    let Entry {
        word,
        parent,
        properties,
        ..
    } = entry_at(&text, offset, &|name| catalog.node(name).is_some())?;
    let mark = if properties { "*" } else { "" };
    Some(format!(
        "{}{mark} {}",
        parent.unwrap_or("root"),
        &text[word]
    ))
}

#[test]
fn entries_follow_the_macro_grammar() {
    for (sample, expected) in [
        ("rsx! { ‸", "root "),
        ("rsx!(Fra‸)", "root Fra"),
        ("tui_lipan::rsx! { Frame { ti‸ } }", "Frame* ti"),
        ("rsx! { prelude::Frame { ‸ } }", "Frame* "),
        (
            "rsx! { ContextProvider::<Map<A, B>> { ‸ } }",
            "ContextProvider* ",
        ),
        (
            "rsx! { VStack { gap: 1, ‸Text { content: \"a\" } } }",
            "VStack* ",
        ),
        // Commas inside values do not start an entry. The one after them does.
        (
            "rsx! { Button { on_click: move |a, b| go(a, b), la‸",
            "Button* la",
        ),
        ("rsx! { Button { on_click: || a || b, la‸", "Button* la"),
        (
            "rsx! { List { items: it.collect::<Map<A, B>>(), se‸",
            "List* se",
        ),
        (
            "rsx! { Text { style: if a { b } else { c }, wi‸",
            "Text* wi",
        ),
        (
            "rsx! { Text { content: r#\"} \"quoted\" {\"#, wi‸",
            "Text* wi",
        ),
        ("rsx! { Text { content: '\"', wi‸", "Text* wi"),
        ("rsx! { Text { content: x as &'a str, wi‸", "Text* wi"),
        ("rsx! { Text { /* } /* } */ */ wi‸", "Text* wi"),
        // Bodies of loops and conditions take children only.
        ("rsx! { VStack { for a in &b { Te‸", "VStack Te"),
        ("rsx! { VStack { for P { a } in b { ‸", "VStack "),
        ("rsx! { VStack { if let P { a } = b { ‸", "VStack "),
        ("rsx! { VStack { if match a { _ => b } { ‸", "VStack "),
        ("rsx! { VStack { if a { B {} } else if c { ‸", "VStack "),
        ("rsx! { VStack { if a { B {} } else { ‸", "VStack "),
        ("rsx! { VStack { if a { B {} } else { C {} }, ‸", "VStack* "),
        // Nodes and macros inside values.
        ("rsx! { CenterPin { top: Frame { ‸", "Frame* "),
        ("rsx! { CenterPin { top: f(rsx! { Frame { ‸", "Frame* "),
        // Unfinished neighbors.
        (
            "rsx! { VStack { Text { content: \"a\" }\n Te‸",
            "VStack* Te",
        ),
        ("rsx! { VStack { Text { content: f( }, Te‸", "VStack* Te"),
        (
            "rsx! { VStack { ga‸\n align: Align::Center } }",
            "VStack* ga",
        ),
    ] {
        assert_eq!(entry(sample).as_deref(), Some(expected), "{sample}");
    }
}

#[test]
fn other_code_offers_nothing() {
    for sample in [
        "fn main() { ‸ }",
        "Button { la‸ }",
        "// rsx! { ‸",
        "/* rsx! { ‸ */",
        "let s = \"rsx! { ‸\";",
        "let s = r#\"rsx! { \" ‸\"#;",
        "ui! { VStack::new() => { ‸ } }",
        "rsx! { Text { content: ‸",
        "rsx! { Text { content: \"a, ‸\" } }",
        "rsx! { Text { // wi‸\n } }",
        "rsx! { Button { on_click: |a, ‸",
        "rsx! { Button { on_click: |_| { ‸",
        "rsx! { Frame { padding: Padding { ‸",
        "rsx! { VStack { for a‸",
        "rsx! { VStack { gap: 1 ‸",
        "rsx! { VStack { prelude::‸",
        "rsx! { Text { content: \"a\" } } fn f() { ‸ }",
    ] {
        assert_eq!(entry(sample), None, "{sample}");
    }
}

#[test]
fn used_properties_surround_the_cursor() {
    let (text, offset) = cursor(
        "rsx! { Frame { title: a, wi‸dth: 1, VStack { gap: 1 }, border: true } } Frame { x: 1 }",
    );
    let entry = entry_at(&text, offset, &|_| true).unwrap();
    assert_eq!(&text[entry.word], "width");
    assert_eq!(entry.used, ["title", "border"]);
}

#[test]
fn symbols_are_names_rather_than_values() {
    let symbol = |sample| {
        let (text, offset) = cursor(sample);
        symbol_at(&text, offset, &|name| name == "Frame").map(|(_, symbol)| match symbol {
            Symbol::Node(name) => name.to_owned(),
            Symbol::Property { node, name } => format!("{node}.{name}"),
        })
    };
    for (sample, expected) in [
        ("rsx! { VSt‸ack { gap: 1 } }", Some("VStack")),
        ("rsx! { VStack { ‸gap: 1 } }", Some("VStack.gap")),
        (
            "rsx! { VStack { for a in b { Text { width‸: 1 } } } }",
            Some("Text.width"),
        ),
        (
            "rsx! { CenterPin { top: Fr‸ame { title: a } } }",
            Some("Frame"),
        ),
        ("rsx! { VStack { padding: Pad‸ding { left: 1 } } }", None),
        ("rsx! { VStack { padding: Padding { le‸ft: 1 } } }", None),
        ("rsx! { Text { content: ga‸p } }", None),
        ("Text { con‸tent: a }", None),
        ("// rsx! { VSt‸ack { } }", None),
    ] {
        assert_eq!(symbol(sample).as_deref(), expected, "{sample}");
    }
}

#[test]
fn catalog_offers_what_the_macro_accepts() {
    let catalog = Catalog::load();
    let documented: Vec<_> = include_str!("../../../../docs/macros.md")
        .lines()
        .skip_while(|line| *line != "### Constructor Keys")
        .skip(1)
        .take_while(|line| !line.starts_with("### "))
        .filter_map(|line| {
            let mut cells = line.strip_prefix("| `")?.split("` | `");
            Some((cells.next()?, cells.next()?))
        })
        .collect();
    assert!(!documented.is_empty());
    for (name, key) in &documented {
        let node = catalog.node(name).expect(name);
        assert_eq!(node.key, Some(*key), "{name}");
        assert!(
            node.properties[*key].signature.contains("fn new("),
            "{name}"
        );
    }
    // Every other widget has a constructor without arguments.
    let keyed = |name| documented.iter().any(|(documented, _)| *documented == name);
    for (name, node) in catalog.children(None) {
        assert_eq!(node.key.is_some(), keyed(name), "{name}");
    }

    let children = |parent| -> Vec<_> {
        let children = catalog.children(Some(parent));
        children.map(|(name, _)| name).collect()
    };
    assert_eq!(children("List"), ["ListItem"]);
    assert_eq!(children("Graph"), ["GraphNode"]);
    assert_eq!(children("GraphNode"), ["GraphNode"]);
    assert_eq!(children("TreeNode"), ["TreeNode"]);
    assert!(children("Animated").contains(&"Button"));
    assert!(
        catalog
            .node("TreeNode")
            .unwrap()
            .properties
            .contains_key("key")
    );
    assert!(children("Text").is_empty());
    assert!(children("AccordionItem").contains(&"Text"));
    assert!(!children("VStack").contains(&"ListItem"));
    let button = &catalog.node("Button").unwrap().properties;
    assert!(button.contains_key("on_click") && button.contains_key("key"));
    assert!(
        !button.contains_key("inherit_hover_style"),
        "takes no value"
    );
    let stack = &catalog.node("VStack").unwrap().properties;
    assert!(!stack.contains_key("child"), "the macro rejects child:");
}

#[test]
fn positions_count_utf16_units_and_clamp() {
    let text = "a🦀é\r\nb\rc\n";
    for (line, character, expected) in [
        (0, 1, 1),
        (0, 2, 1), // Inside the surrogate pair.
        (0, 3, 5),
        (0, 4, 7),
        (0, 99, 7),
        (1, 1, 10),
        (2, 0, 11),
        (3, 0, 13),
        (9, 0, 13),
    ] {
        let position = json!({ "line": line, "character": character });
        assert_eq!(
            position::offset(text, &position),
            Some(expected),
            "{position}"
        );
    }
    assert_eq!(
        position::range(text, &(5..12)),
        json!({
            "start": { "line": 0, "character": 3 },
            "end": { "line": 2, "character": 1 },
        })
    );
    assert_eq!(
        position::offset(text, &json!({ "line": -1, "character": 0 })),
        None
    );
}
