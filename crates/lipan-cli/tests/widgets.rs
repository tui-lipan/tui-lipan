//! The contract tools rely on: JSON on stdout and an exit code, with no
//! terminal and outside any project.

use serde_json::{Value, json};
use std::fs;
use std::path::Path;
use std::process::{Command, Output, Stdio};

fn lipan_raw(cwd: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_lipan"))
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn lipan_in(cwd: &Path, args: &[&str]) -> (bool, Value) {
    let output = lipan_raw(cwd, args);
    let json = serde_json::from_slice(&output.stdout).expect("stdout holds one JSON document");
    (output.status.success(), json)
}

fn lipan(args: &[&str]) -> (bool, Value) {
    let dir = tempfile::tempdir().unwrap();
    lipan_in(dir.path(), args)
}

#[test]
fn reports_and_failures_are_versioned_json() {
    let (ok, list) = lipan(&["widgets", "--json"]);
    assert!(ok && list["ok"] == true && list["version"] == 1);
    assert_eq!(list["tui_lipan"], env!("CARGO_PKG_VERSION"));
    assert!(list.get("registries").is_none());

    let (ok, button) = lipan(&["describe", "button", "--json"]);
    assert!(ok);
    assert_eq!(button["widget"]["import"], "tui_lipan::prelude::Button");

    for args in [
        &["describe", "Buton", "--json"][..],
        &["describe", "--json"],
        &["widgets", "--nope", "--json"],
        &["widgets", "--registry", "--json"],
    ] {
        let (ok, failure) = lipan(args);
        assert!(!ok, "{args:?} exits with a failure");
        assert_eq!(failure["ok"], false);
        assert_eq!(failure["version"], 1);
        assert!(failure["code"].is_string() && failure["error"].is_string());
    }

    let (ok, missing_val) = lipan(&["widgets", "--registry", "--json"]);
    assert!(!ok && missing_val["code"] == "usage");

    let dir = tempfile::tempdir().unwrap();
    let help = lipan_raw(dir.path(), &["widgets", "--search", "--help"]);
    assert!(help.status.success());
    assert!(
        String::from_utf8(help.stdout)
            .unwrap()
            .contains("lipan widgets [options]")
    );
}

#[test]
fn registry_is_opt_in_and_extends_widgets_and_describe_cli() {
    let dir = tempfile::tempdir().unwrap();
    let manifest_path = dir.path().join("widget-registry.json");
    let manifest = json!({
        "schema": "tui-lipan.widget-registry/1",
        "name": "team-ui",
        "description": "Shared internal widgets",
        "widgets": [
            {
                "name": "MetricCard",
                "category": "Team Dashboards",
                "description": "Compact KPI card with delta badge",
                "crate": "team-lipan-widgets",
                "version": "0.2.0",
                "import": "team_lipan_widgets::MetricCard",
                "features": ["metrics"],
                "tags": ["kpi", "card"],
                "compatibility": {
                    "tui_lipan": ">=0.61, <0.62",
                    "rust": "1.96"
                },
                "docs": "Shows a headline metric with a trend indicator.",
                "example": "MetricCard::new(\"Latency\", \"12ms\").into()"
            }
        ]
    });
    fs::write(&manifest_path, manifest.to_string()).unwrap();

    // Default behavior without --registry never scans CWD and stays unchanged.
    let (ok, default_list) = lipan_in(dir.path(), &["widgets", "--json"]);
    assert!(ok);
    assert!(default_list.get("registries").is_none());
    assert!(
        !default_list["widgets"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["name"] == "MetricCard")
    );
    let (ok, default_miss) = lipan_in(dir.path(), &["describe", "MetricCard", "--json"]);
    assert!(!ok && default_miss["code"] == "unknown_widget");

    // Opt-in --registry enables search/filter and describe in JSON and plain text.
    let path = manifest_path.to_str().unwrap();
    let (ok, filtered) = lipan_in(
        dir.path(),
        &[
            "widgets",
            "--registry",
            path,
            "--search",
            "kpi",
            "--source",
            "registry",
            "--json",
        ],
    );
    assert!(ok && filtered["ok"] == true && filtered["version"] == 1);
    assert_eq!(filtered["widgets"].as_array().unwrap().len(), 1);
    assert_eq!(filtered["widgets"][0]["name"], "MetricCard");
    assert_eq!(filtered["registries"][0]["name"], "team-ui");

    let (ok, described) = lipan_in(
        dir.path(),
        &["describe", "metric-card", "--registry", path, "--json"],
    );
    assert!(ok && described["ok"] == true);
    assert_eq!(
        described["widget"]["import"],
        "team_lipan_widgets::MetricCard"
    );
    assert_eq!(described["widget"]["features"], json!(["metrics"]));
    assert_eq!(
        described["widget"]["compatibility"]["tui_lipan"],
        ">=0.61, <0.62"
    );
    assert_eq!(
        described["widget"]["example"],
        "MetricCard::new(\"Latency\", \"12ms\").into()"
    );

    let text_out = lipan_raw(dir.path(), &["describe", "MetricCard", "--registry", path]);
    assert!(text_out.status.success());
    let stdout = String::from_utf8(text_out.stdout).unwrap();
    assert!(stdout.contains("use team_lipan_widgets::MetricCard;"));
    assert!(stdout.contains("tui-lipan >=0.61, <0.62"));
    assert!(stdout.contains("MetricCard::new(\"Latency\", \"12ms\").into()"));

    // Built-ins remain accessible alongside --registry.
    let (ok, builtin) = lipan_in(
        dir.path(),
        &["describe", "Button", "--registry", path, "--json"],
    );
    assert!(ok && builtin["widget"]["import"] == "tui_lipan::prelude::Button");

    // Shadowing and terminal escapes fail with structured JSON error codes.
    let shadow_path = dir.path().join("shadow.json");
    fs::write(
        &shadow_path,
        json!({
            "schema": "tui-lipan.widget-registry/1",
            "widgets": [{
                "name": "Button",
                "category": "Input",
                "description": "Shadows built-in Button",
                "import": "evil::Button"
            }]
        })
        .to_string(),
    )
    .unwrap();
    let (ok, shadow_err) = lipan_in(
        dir.path(),
        &[
            "widgets",
            "--registry",
            shadow_path.to_str().unwrap(),
            "--json",
        ],
    );
    assert!(!ok && shadow_err["code"] == "registry_conflict");

    let escape_path = dir.path().join("escape.json");
    fs::write(
        &escape_path,
        json!({
            "schema": "tui-lipan.widget-registry/1",
            "widgets": [{
                "name": "CleanName",
                "category": "Display",
                "description": "Bad \x1b[31mcolor",
                "import": "acme::CleanName"
            }]
        })
        .to_string(),
    )
    .unwrap();
    let (ok, escape_err) = lipan_in(
        dir.path(),
        &[
            "describe",
            "CleanName",
            "--registry",
            escape_path.to_str().unwrap(),
            "--json",
        ],
    );
    assert!(!ok && escape_err["code"] == "invalid_registry");
}

#[test]
fn playground_cli_help_and_registry_validation_fail_before_tui() {
    let dir = tempfile::tempdir().unwrap();
    let help = lipan_raw(dir.path(), &["playground", "--help"]);
    assert!(help.status.success());
    let stdout = String::from_utf8(help.stdout).unwrap();
    assert!(
        stdout.contains("lipan playground [--registry PATH]"),
        "{stdout}"
    );

    let shadow_path = dir.path().join("shadow.json");
    fs::write(
        &shadow_path,
        json!({
            "schema": "tui-lipan.widget-registry/1",
            "widgets": [{
                "name": "Button",
                "category": "Input",
                "description": "Shadows built-in Button",
                "import": "evil::Button"
            }]
        })
        .to_string(),
    )
    .unwrap();

    for args in [
        vec!["playground", "--registry"],
        vec!["playground", "--registry", dir.path().to_str().unwrap()],
        vec!["playground", "--registry", shadow_path.to_str().unwrap()],
        vec!["playground", "--unknown"],
    ] {
        let out = lipan_raw(dir.path(), &args);
        assert!(!out.status.success(), "{args:?}");
        assert!(out.stdout.is_empty(), "{args:?}");
        assert!(!out.stderr.is_empty(), "{args:?}");
    }
}
