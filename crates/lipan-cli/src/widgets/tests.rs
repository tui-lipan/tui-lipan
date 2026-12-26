use super::*;
use std::fs;
use std::path::Path;

fn describe(name: &str) -> Value {
    report(true, &[name.into()]).unwrap_or_else(|failure| panic!("{name}: {}", failure.message))
}

fn call(describe: bool, args: &[&str]) -> Result<Value, Failure> {
    let args: Vec<OsString> = args.iter().map(OsString::from).collect();
    report(describe, &args)
}

fn write_manifest(dir: &Path, file: &str, value: &Value) -> String {
    let path = dir.join(file);
    fs::write(&path, value.to_string()).unwrap();
    path.to_str().unwrap().to_owned()
}

fn sample_manifest() -> Value {
    json!({
        "schema": registry::REGISTRY_SCHEMA,
        "name": "acme-widgets",
        "description": "Internal dashboard widgets for Acme TUI apps",
        "widgets": [
            {
                "name": "MetricCard",
                "category": "Display (Read-Only)",
                "description": "Compact KPI card with label, value, and delta badge",
                "crate": "acme-lipan-widgets",
                "version": "0.3.0",
                "import": "acme_lipan_widgets::MetricCard",
                "features": ["metrics"],
                "tags": ["kpi", "dashboard", "card"],
                "compatibility": {
                    "tui_lipan": ">=0.61, <0.62",
                    "rust": "1.96",
                    "platforms": ["unix", "windows"],
                    "notes": "Uses halfblock glyphs when truecolor is unavailable."
                },
                "docs": "Displays a titled metric with an optional trend delta.\nFits narrow sidebars down to 16 cells.",
                "docs_url": "https://internal.example/acme-lipan-widgets/metric-card",
                "repository": "https://github.com/acme/acme-lipan-widgets",
                "properties": [
                    {
                        "name": "delta",
                        "type": "impl Into<Arc<str>>",
                        "default": "None",
                        "description": "Optional trend badge shown beside the value"
                    }
                ],
                "callbacks": [
                    {
                        "name": "on_select",
                        "payload": "MetricSelectEvent",
                        "description": "Fired when the card is activated"
                    }
                ],
                "example": "MetricCard::new(\"Requests\", \"1,240/s\")\n    .delta(\"+4.2%\")\n    .into()"
            },
            {
                "name": "ApprovalBar",
                "category": "Team Workflows",
                "description": "Two-step sign-off footer with keyboard confirmation",
                "crate": "acme-lipan-widgets",
                "version": "0.3.0",
                "import": "acme_lipan_widgets::ApprovalBar",
                "features": ["workflows"],
                "tags": ["review", "signoff"]
            }
        ]
    })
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
    let catalog = Catalog::load(&[]).unwrap();
    let list = catalog.list(&ListFilter::default());
    let widgets = list["widgets"].as_array().unwrap();
    assert_eq!(
        widgets.len(),
        catalog.api["widgets"].as_object().unwrap().len()
    );
    assert!(list.get("registries").is_none());
    for row in widgets {
        let name = str(&row["name"]);
        assert!(row.get("origin").is_none(), "{name}");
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
        (true, vec!["Button", "--search", "btn"]),
        (false, vec!["Button"]),
        (false, vec!["--registry"]),
        (false, vec!["--source", "remote"]),
        (false, vec!["--search", "a", "--search", "b"]),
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

#[test]
fn registry_extends_listing_search_filters_and_describe() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_manifest(dir.path(), "team.json", &sample_manifest());

    // Combined list merges shared category without duplicating the heading.
    let combined = call(false, &["--registry", &path]).unwrap();
    assert_eq!(combined["registries"].as_array().unwrap().len(), 1);
    let rendered_list = text::render(&combined);
    assert_eq!(rendered_list.matches("\nDisplay (Read-Only)\n").count(), 1);
    assert!(rendered_list.contains("MetricCard"));
    assert!(rendered_list.contains("[registry: acme-widgets]"));
    assert!(rendered_list.contains("Team Workflows"));
    assert!(rendered_list.contains("ApprovalBar"));

    // Search, category, feature, and source filters narrow results cleanly.
    let by_search = call(false, &["--registry", &path, "--search", "kpi delta"]).unwrap();
    let names: Vec<_> = by_search["widgets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| str(&w["name"]))
        .collect();
    assert_eq!(names, ["MetricCard"]);

    let by_feature = call(false, &["--registry", &path, "--feature", "workflows"]).unwrap();
    assert_eq!(by_feature["widgets"].as_array().unwrap().len(), 1);
    assert_eq!(by_feature["widgets"][0]["name"], "ApprovalBar");

    let builtin_only = call(
        false,
        &[
            "--registry",
            &path,
            "--category",
            "display",
            "--source",
            "built-in",
        ],
    )
    .unwrap();
    assert!(
        builtin_only["widgets"]
            .as_array()
            .unwrap()
            .iter()
            .all(|w| w.get("origin").is_none())
    );

    let registry_only = call(false, &["--registry", &path, "--source", "registry"]).unwrap();
    assert_eq!(registry_only["widgets"].as_array().unwrap().len(), 2);

    let empty = call(false, &["--search", "definitely-no-widget-matches"]).unwrap();
    assert_eq!(empty["widgets"], json!([]));
    assert_eq!(text::render(&empty).trim(), "No matching widgets.");

    // Describe resolves both built-ins and registry widgets (case/separator insensitive).
    let built_in = call(true, &["Button", "--registry", &path]).unwrap();
    assert_eq!(built_in["widget"]["import"], "tui_lipan::prelude::Button");

    let described = call(true, &["metric-card", "--registry", &path]).unwrap();
    let widget = &described["widget"];
    assert_eq!(widget["name"], "MetricCard");
    assert_eq!(widget["origin"], "registry");
    assert_eq!(widget["import"], "acme_lipan_widgets::MetricCard");
    assert_eq!(widget["features"], json!(["metrics"]));
    assert_eq!(widget["compatibility"]["tui_lipan"], ">=0.61, <0.62");
    assert_eq!(widget["compatibility"]["rust"], "1.96");

    let rendered_desc = text::render(&described);
    for expected in [
        "MetricCard  (Display (Read-Only) · registry)",
        "use acme_lipan_widgets::MetricCard;",
        "Crate   acme-lipan-widgets 0.3.0",
        "Needs   [feature metrics]",
        "Compat  tui-lipan >=0.61, <0.62 · rust 1.96 · platforms unix, windows",
        "Documentation",
        "Compatibility notes",
        "Properties",
        "delta: impl Into<Arc<str>> = None",
        "Callbacks",
        "on_select(Callback<MetricSelectEvent>)",
        "Example",
        "MetricCard::new(\"Requests\", \"1,240/s\")",
    ] {
        assert!(
            rendered_desc.contains(expected),
            "missing {expected} in:\n{rendered_desc}"
        );
    }

    // Typo suggestions include registry widgets too.
    let miss = call(true, &["MetircCard", "--registry", &path])
        .err()
        .unwrap();
    assert_eq!(miss.code, "unknown_widget");
    assert!(
        miss.suggestions.iter().any(|s| s == "MetricCard"),
        "{:?}",
        miss.suggestions
    );
}

#[test]
fn registry_rejects_shadowing_and_ambiguous_entries() {
    let dir = tempfile::tempdir().unwrap();

    // Shadows built-in widget (even with different separators/case).
    let shadow_widget = write_manifest(
        dir.path(),
        "shadow-widget.json",
        &json!({
            "schema": registry::REGISTRY_SCHEMA,
            "widgets": [{
                "name": "Text_Area",
                "category": "Input",
                "description": "Shadow attempt",
                "import": "evil_crate::Text_Area"
            }]
        }),
    );
    let err = call(false, &["--registry", &shadow_widget]).err().unwrap();
    assert_eq!(err.code, "registry_conflict");
    assert!(err.message.contains("TextArea"), "{}", err.message);

    // Shadows built-in companion type.
    let shadow_type = write_manifest(
        dir.path(),
        "shadow-type.json",
        &json!({
            "schema": registry::REGISTRY_SCHEMA,
            "widgets": [{
                "name": "Table_Row",
                "category": "Data",
                "description": "Shadow type attempt",
                "import": "evil_crate::Table_Row"
            }]
        }),
    );
    let err = call(false, &["--registry", &shadow_type]).err().unwrap();
    assert_eq!(err.code, "registry_conflict");
    assert!(err.message.contains("TableRow"), "{}", err.message);

    // Ambiguous duplicate inside one manifest (normalized collision).
    let dup_single = write_manifest(
        dir.path(),
        "dup-single.json",
        &json!({
            "schema": registry::REGISTRY_SCHEMA,
            "widgets": [
                {
                    "name": "MetricCard",
                    "category": "Display",
                    "description": "First",
                    "import": "acme::MetricCard"
                },
                {
                    "name": "Metric_Card",
                    "category": "Display",
                    "description": "Second",
                    "import": "acme::Metric_Card"
                }
            ]
        }),
    );
    let err = call(false, &["--registry", &dup_single]).err().unwrap();
    assert_eq!(err.code, "registry_conflict");
    assert!(err.message.contains("ambiguous"), "{}", err.message);

    // Ambiguous collision across two separate --registry files.
    let a = write_manifest(
        dir.path(),
        "a.json",
        &json!({
            "schema": registry::REGISTRY_SCHEMA,
            "widgets": [{
                "name": "StatusTile",
                "category": "Display",
                "description": "From A",
                "import": "crate_a::StatusTile"
            }]
        }),
    );
    let b = write_manifest(
        dir.path(),
        "b.json",
        &json!({
            "schema": registry::REGISTRY_SCHEMA,
            "widgets": [{
                "name": "Status_Tile",
                "category": "Display",
                "description": "From B",
                "import": "crate_b::Status_Tile"
            }]
        }),
    );
    let err = call(true, &["StatusTile", "--registry", &a, "--registry", &b])
        .err()
        .unwrap();
    assert_eq!(err.code, "registry_conflict");

    // Spoofing built-in crate import path is rejected.
    let spoof_import = write_manifest(
        dir.path(),
        "spoof.json",
        &json!({
            "schema": registry::REGISTRY_SCHEMA,
            "widgets": [{
                "name": "CustomCard",
                "category": "Display",
                "description": "Spoofed import",
                "import": "tui_lipan::prelude::CustomCard"
            }]
        }),
    );
    let err = call(false, &["--registry", &spoof_import]).err().unwrap();
    assert_eq!(err.code, "registry_conflict");
}

#[test]
fn registry_rejects_terminal_escapes_non_data_fields_and_directories() {
    let dir = tempfile::tempdir().unwrap();

    // Directory scanning is refused.
    let err = call(false, &["--registry", dir.path().to_str().unwrap()])
        .err()
        .unwrap();
    assert_eq!(err.code, "invalid_registry");
    assert!(err.message.contains("directory"), "{}", err.message);

    // Unknown/executable fields are rejected (strict data only).
    let exec_manifest = write_manifest(
        dir.path(),
        "exec.json",
        &json!({
            "schema": registry::REGISTRY_SCHEMA,
            "widgets": [{
                "name": "SafeName",
                "category": "Display",
                "description": "Has disallowed install hook",
                "import": "acme::SafeName",
                "install": "cargo install evil"
            }]
        }),
    );
    let err = call(false, &["--registry", &exec_manifest]).err().unwrap();
    assert_eq!(err.code, "invalid_registry");
    assert!(err.message.contains("unknown field"), "{}", err.message);

    // Non-http(s) URLs are rejected.
    let bad_url = write_manifest(
        dir.path(),
        "bad-url.json",
        &json!({
            "schema": registry::REGISTRY_SCHEMA,
            "widgets": [{
                "name": "SafeName",
                "category": "Display",
                "description": "Bad URL",
                "import": "acme::SafeName",
                "docs_url": "file:///etc/passwd"
            }]
        }),
    );
    let err = call(false, &["--registry", &bad_url]).err().unwrap();
    assert_eq!(err.code, "invalid_registry");

    // Terminal escapes, C1 CSI, CR, and bidi overrides are rejected across fields.
    for (idx, payload) in [
        "Safe \x1b[31mred",
        "Safe \u{009b}31mcsi",
        "Safe \roverwrite",
        "Safe \u{202e}spoof",
        "Safe \x07bell",
    ]
    .into_iter()
    .enumerate()
    {
        let mut manifest = sample_manifest();
        if idx % 2 == 0 {
            manifest["widgets"][0]["description"] = json!(payload);
        } else {
            manifest["widgets"][0]["docs"] = json!(payload);
        }
        let path = write_manifest(dir.path(), &format!("esc-{idx}.json"), &manifest);
        let err = call(false, &["--registry", &path]).err().unwrap();
        assert_eq!(err.code, "invalid_registry", "payload {payload:?}");
        assert!(!err.message.contains('\x1b'), "raw escape leaked in error");
        assert!(
            !err.message.contains('\u{009b}'),
            "raw C1 CSI leaked in error"
        );
    }
}
