use super::catalog::Catalog;
use super::definition::{self, BuiltinDocCache, file_uri_to_path, path_to_file_uri};
use super::diagnostics;
use super::position;
use super::scan::{Entry, Symbol, entry_at, symbol_at};
use serde_json::json;
use std::fs;
use std::path::PathBuf;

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
    } = entry_at(&text, offset, &|qualifier, name| {
        catalog.resolve_node(qualifier, name).is_some()
    })?;
    let mark = if properties { "*" } else { "" };
    Some(format!(
        "{}{mark} {}",
        parent.map_or("root", |node| node.name),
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
    let entry = entry_at(&text, offset, &|_, _| true).unwrap();
    assert_eq!(&text[entry.word], "width");
    assert_eq!(entry.used, ["title", "border"]);
}

#[test]
fn symbols_are_names_rather_than_values() {
    let symbol = |sample| {
        let (text, offset) = cursor(sample);
        symbol_at(&text, offset, &|_, name| name == "Frame").map(|(_, symbol)| match symbol {
            Symbol::Node(node) => node.name.to_owned(),
            Symbol::Property { node, name } => format!("{}.{name}", node.name),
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
        assert_eq!(node.key.as_deref(), Some(*key), "{name}");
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
        let children = catalog.children(catalog.node(parent));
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

fn diag_codes(catalog: &Catalog, text: &str) -> Vec<String> {
    diagnostics::collect(text, catalog)
        .into_iter()
        .map(|d| d["code"].as_str().unwrap().to_owned())
        .collect()
}

fn sample_registry_catalog(dir: &std::path::Path) -> (Catalog, PathBuf) {
    let manifest_path = dir.join("team-widgets.json");
    let manifest = serde_json::to_string(&json!({
        "schema": "tui-lipan.widget-registry/1",
        "name": "acme-widgets",
        "widgets": [
            {
                "name": "MetricCard",
                "category": "Display (Read-Only)",
                "description": "🦀 Compact KPI card with delta badge",
                "crate": "acme-lipan-widgets",
                "version": "0.3.0",
                "import": "acme_lipan_widgets::MetricCard",
                "features": ["metrics"],
                "compatibility": {
                    "tui_lipan": ">=0.62",
                    "rust": "1.96"
                },
                "docs": "Displays a titled metric with a trend delta.",
                "properties": [
                    {
                        "name": "delta",
                        "type": "impl Into<Arc<str>>",
                        "default": "None",
                        "description": "Optional trend badge"
                    }
                ],
                "callbacks": [
                    {
                        "name": "on_select",
                        "payload": "MetricSelectEvent",
                        "description": "Fired on activation"
                    }
                ],
                "example": "MetricCard::new(\"RPS\", \"1200\").delta(\"+4%\").into()"
            }
        ]
    }))
    .unwrap();
    fs::write(&manifest_path, format!("\r\n  {manifest}")).unwrap();
    let loaded =
        crate::widgets::load_registries_with_spans(std::slice::from_ref(&manifest_path)).unwrap();
    (Catalog::load_with_registries(&loaded), manifest_path)
}

#[test]
fn diagnostics_catch_confident_rsx_mistakes_and_leave_unfinished_or_custom_code_safe() {
    let temp = tempfile::tempdir().unwrap();
    let (catalog, _) = sample_registry_catalog(temp.path());

    // Confident mistakes
    assert_eq!(
        diag_codes(&catalog, r#"rsx! { Button {} }"#),
        ["missing-constructor-key"]
    );
    assert_eq!(
        diag_codes(&catalog, r#"rsx! { Button { disabled: true } }"#),
        ["missing-constructor-key"]
    );
    assert_eq!(
        diag_codes(&catalog, r#"rsx! { VStack { child: x } }"#),
        ["disallowed-child-prop"]
    );
    assert_eq!(
        diag_codes(&catalog, r#"rsx! { MyWidget { children: items } }"#),
        ["disallowed-child-prop"]
    );
    assert_eq!(
        diag_codes(
            &catalog,
            r#"rsx! { Tabs { Tab { label: "A", key: "k" } } }"#
        ),
        ["unsupported-key"]
    );
    assert_eq!(
        diag_codes(
            &catalog,
            r#"rsx! { Button { label: "Ok", disabld: true } }"#
        ),
        ["unknown-property"]
    );
    let typo = diagnostics::collect(
        r#"rsx! { Button { label: "Ok", disabld: true } }"#,
        &catalog,
    );
    assert!(
        typo[0]["message"]
            .as_str()
            .unwrap()
            .contains("did you mean `disabled`?"),
        "{typo:?}"
    );
    assert_eq!(
        diag_codes(
            &catalog,
            r#"rsx! { Text { content: "hi", Button { label: "x" } } }"#
        ),
        ["unexpected-child"]
    );
    assert_eq!(
        diag_codes(
            &catalog,
            r#"rsx! { Text { content: "hi", if show { Button { label: "x" } } } }"#
        ),
        ["unexpected-child"]
    );
    assert_eq!(
        diag_codes(&catalog, r#"rsx! { List { Text { content: "x" } } }"#),
        ["invalid-child-type"]
    );
    assert_eq!(
        diag_codes(&catalog, r#"rsx! { VStack { ListItem { label: "x" } } }"#),
        ["invalid-child-type"]
    );
    assert_eq!(
        diag_codes(
            &catalog,
            r#"rsx! { Frame { Text { content: "a" }, Text { content: "b" } } }"#
        ),
        ["too-many-children"]
    );
    assert_eq!(
        diag_codes(&catalog, r#"rsx! { ListItem { label: "a" } }"#),
        ["non-element-root"]
    );

    // Valid built-in rsx, unfinished edits, IntoElement methods, custom and registry code stay quiet.
    for safe in [
        r#"rsx! { Button { label: "Ok", disabled: true, reflows: true, key: "k" } }"#,
        r#"rsx! { List { render_rows: |r| r.into(), ListItem { label: "A", key: "a" } } }"#,
        r#"rsx! { Frame { if a { Text { content: "1" } } else { Text { content: "2" } } } }"#,
        r#"rsx! { Button { "#,
        r#"rsx! { Button { la"#,
        r#"rsx! { Button { la }"#,
        r#"rsx! { Button { disabled: }"#,
        r#"rsx! { Button { label: "Ok", dis }"#,
        r#"rsx! { VStack { MyCustomWidget { foo: 1, bar: 2, Text { content: "ok" } } } }"#,
        r#"rsx! { VStack { MetricCard { delta: "+2%", undocumented_extra: true } } }"#,
        r#"rsx! { VStack { model::Text { custom_field: 1 } } }"#,
        r#"fn f() { let x = Button { bogus: 1 }; }"#,
        r#"// rsx! { Button {} }"#,
    ] {
        assert_eq!(diag_codes(&catalog, safe), Vec::<String>::new(), "{safe}");
    }
}

#[test]
fn qualified_widgets_resolve_only_in_the_correct_namespace() {
    let dir = tempfile::tempdir().unwrap();
    let (catalog, _) = sample_registry_catalog(dir.path());
    let server = super::Server::with_catalog(catalog);
    let mut cache = BuiltinDocCache::default();
    for (path, property, recognized) in [
        ("model::Text", "content", false),
        ("tui_lipan::prelude::Text", "content", true),
        ("other::MetricCard", "delta", false),
        ("acme_lipan_widgets :: MetricCard", "delta", true),
    ] {
        let src = format!("rsx! {{ {path} {{ {property}: value }} }}");
        let prop = src.find(property).unwrap();
        for offset in [src[..prop].rfind('{').unwrap() - 1, prop] {
            assert_eq!(!server.hover(&src, offset).is_null(), recognized, "{src}");
            assert_eq!(
                definition::resolve(
                    &src,
                    offset,
                    "untitled:a.rs",
                    &server.catalog,
                    &[],
                    &mut cache
                )
                .is_some(),
                recognized,
                "{src}"
            );
        }
        let items = server.complete(&src, prop);
        assert_eq!(
            items["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|i| i["label"] == property),
            recognized,
            "{src}"
        );
    }
}

#[test]
fn definitions_resolve_registry_entries_real_source_and_offline_docs_without_bogus_uris() {
    let temp = tempfile::tempdir().unwrap();
    let (catalog, manifest_path) = sample_registry_catalog(temp.path());
    let mut cache = BuiltinDocCache::default();

    // 1. Registry widget and its property/callback jump straight into the local JSON file.
    let reg_src = r#"rsx! { VStack { MetricCard { delta: "+4%", on_select: cb } } }"#;
    let manifest_uri = path_to_file_uri(&manifest_path).unwrap();
    let manifest_text = fs::read_to_string(&manifest_path).unwrap();
    for name in ["MetricCard", "delta", "on_select"] {
        let offset = reg_src.find(name).unwrap();
        let loc = definition::resolve(reg_src, offset, "untitled:a.rs", &catalog, &[], &mut cache)
            .unwrap();
        assert_eq!(loc["uri"], manifest_uri);
        let start = manifest_text.find(&format!("\"{name}\"")).unwrap() + 1;
        assert_eq!(
            loc["range"],
            position::range(&manifest_text, &(start..start + name.len()))
        );
    }

    // 2. Built-in widget and property jump to real source when workspace is the repo checkout.
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    let builtin_src = r#"rsx! { Button { label: "Go", on_click: cb, min_width: Length::Px(10) } }"#;
    let btn_off = builtin_src.find("Button").unwrap() + 1;
    let btn_loc = definition::resolve(
        builtin_src,
        btn_off,
        "untitled:a.rs",
        &catalog,
        std::slice::from_ref(&repo_root),
        &mut cache,
    )
    .expect("real Button source");
    let btn_path = file_uri_to_path(btn_loc["uri"].as_str().unwrap()).unwrap();
    assert!(btn_path.is_file() && btn_path.ends_with("src/widgets/button/mod.rs"));

    // Form::new and Field::new share a file. The constructor key belongs to Field.
    let (field, offset) = cursor(r#"rsx! { Field { la‸bel: "Name" } }"#);
    let loc = definition::resolve(
        &field,
        offset,
        "untitled:a.rs",
        &catalog,
        std::slice::from_ref(&repo_root),
        &mut cache,
    )
    .unwrap();
    let path = file_uri_to_path(loc["uri"].as_str().unwrap()).unwrap();
    let file = fs::read_to_string(path).unwrap();
    let start = position::offset(&file, &loc["range"]["start"]).unwrap();
    assert!(file[start..].starts_with("new(label"), "{loc}");

    let mw_off = builtin_src.find("min_width").unwrap() + 1;
    let mw_loc = definition::resolve(
        builtin_src,
        mw_off,
        "untitled:a.rs",
        &catalog,
        std::slice::from_ref(&repo_root),
        &mut cache,
    )
    .expect("real IntoElement source");
    let mw_path = file_uri_to_path(mw_loc["uri"].as_str().unwrap()).unwrap();
    assert!(mw_path.is_file() && mw_path.ends_with("src/core/element.rs"));

    // 3. Built-in widget outside any checkout yields a real offline Markdown doc file (no bogus URI).
    let doc_loc = definition::resolve(
        builtin_src,
        btn_off,
        "untitled:a.rs",
        &catalog,
        &[],
        &mut cache,
    )
    .expect("offline doc fallback");
    let doc_path = file_uri_to_path(doc_loc["uri"].as_str().unwrap()).unwrap();
    assert!(doc_path.is_file(), "{doc_loc}");
    assert!(fs::read_to_string(&doc_path).unwrap().contains("# Button"));

    let click_off = builtin_src.find("on_click").unwrap() + 2;
    let click_doc_loc = definition::resolve(
        builtin_src,
        click_off,
        "untitled:a.rs",
        &catalog,
        &[],
        &mut cache,
    )
    .expect("offline prop doc fallback");
    let click_doc_path = file_uri_to_path(click_doc_loc["uri"].as_str().unwrap()).unwrap();
    let click_doc = fs::read_to_string(&click_doc_path).unwrap();
    let click_line = click_doc_loc["range"]["start"]["line"].as_u64().unwrap() as usize;
    assert!(
        click_doc
            .lines()
            .nth(click_line)
            .unwrap()
            .contains("on_click"),
        "{click_doc_loc}"
    );

    // 4. Unknown custom widget returns None (never a bogus URI).
    let custom = r#"rsx! { UnknownWidget { foo: 1 } }"#;
    let unk_off = custom.find("UnknownWidget").unwrap() + 2;
    assert_eq!(
        definition::resolve(custom, unk_off, "untitled:a.rs", &catalog, &[], &mut cache),
        None
    );

    // 5. URI encoding round-trips paths with spaces and rejects non-local schemes.
    let spaced = temp.path().join("my team widgets.json");
    fs::write(&spaced, "{}").unwrap();
    let uri = path_to_file_uri(&spaced).unwrap();
    assert!(uri.contains("%20"), "{uri}");
    assert_eq!(
        file_uri_to_path(&uri).unwrap(),
        fs::canonicalize(&spaced).unwrap()
    );
    assert_eq!(file_uri_to_path("untitled:view.rs"), None);
    assert_eq!(file_uri_to_path("https://example.com/a.rs"), None);
    assert_eq!(file_uri_to_path("file://remote-host/a.rs"), None);
}
