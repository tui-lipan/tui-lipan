//! Offline semantic UI diff for two `tui-lipan.semantic/2` snapshot files.
pub(crate) mod compare;
mod render;
mod validate;

use std::ffi::OsString;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use serde_json::{Value, json};

use compare::Changes;
use validate::{SEMANTIC_SCHEMA, load_snapshot};

const FORMAT_VERSION: u64 = 1;

const HELP: &str = "lipan diff BEFORE.json AFTER.json [options]

Compare two tui-lipan.semantic/2 semantic snapshot files offline without a
terminal. Works on all platforms.

  --json    Print one versioned JSON report (version 1) to stdout
  --check   Exit with status 1 when any semantic change is detected

Exit status:
  0  Snapshots compared cleanly (and matched when --check is set)
  1  Changes detected with --check
  2  Invalid arguments, unreadable file, or invalid semantic snapshot

Capture real tui-lipan.semantic/2 files with `lipan debug` (`snapshot NEW.json`),
the control socket (`snapshot json`), or `AutomationSession` (`CheckpointSink::Json`).";

#[derive(Debug, PartialEq, Eq)]
struct Options {
    before: PathBuf,
    after: PathBuf,
    json: bool,
    check: bool,
}

impl Options {
    fn parse(args: &[OsString]) -> Result<Self, String> {
        let mut json = false;
        let mut check = false;
        let mut positional = Vec::new();
        let mut after_double_dash = false;

        for arg in args {
            if !after_double_dash {
                match arg.to_str() {
                    Some("--") => {
                        after_double_dash = true;
                        continue;
                    }
                    Some("--json") => {
                        json = true;
                        continue;
                    }
                    Some("--check") => {
                        check = true;
                        continue;
                    }
                    Some(flag) if flag.starts_with('-') => {
                        return Err(format!("unknown option {flag:?}. Try `lipan diff --help`"));
                    }
                    _ => {}
                }
            }
            positional.push(PathBuf::from(arg));
        }

        let [before, after]: [PathBuf; 2] = positional.try_into().map_err(|paths: Vec<_>| {
            if paths.len() < 2 {
                "expected BEFORE.json and AFTER.json. Try `lipan diff --help`".to_owned()
            } else {
                "expected only BEFORE.json and AFTER.json. Try `lipan diff --help`".to_owned()
            }
        })?;

        Ok(Self {
            before,
            after,
            json,
            check,
        })
    }
}

pub(super) fn run(args: &[OsString]) -> ExitCode {
    let mut flags = args.iter().take_while(|arg| *arg != "--");
    if flags.any(|arg| arg == "--help" || arg == "-h") {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    }

    let wants_json = args
        .iter()
        .take_while(|arg| *arg != "--")
        .any(|arg| arg == "--json");

    let (code, output) = execute(args, wants_json);
    match output {
        Output::Stdout(text) => {
            if let Err(err) = write_stdout(&text) {
                if err.kind() != io::ErrorKind::BrokenPipe {
                    eprintln!("lipan: cannot write output: {err}");
                }
                return ExitCode::from(2);
            }
        }
        Output::Stderr(text) => {
            eprintln!("lipan: {text}");
        }
    }
    code
}

enum Output {
    Stdout(String),
    Stderr(String),
}

fn write_stdout(text: &str) -> io::Result<()> {
    let mut out = io::stdout().lock();
    out.write_all(text.as_bytes())?;
    out.flush()
}

fn execute(args: &[OsString], wants_json: bool) -> (ExitCode, Output) {
    let options = match Options::parse(args) {
        Ok(options) => options,
        Err(error) => return fail(error, wants_json),
    };

    let before = match load_snapshot(&options.before) {
        Ok(snapshot) => snapshot,
        Err(error) => return fail(error, options.json),
    };
    let after = match load_snapshot(&options.after) {
        Ok(snapshot) => snapshot,
        Err(error) => return fail(error, options.json),
    };

    let changes = compare::compare(&before, &after);
    let before_label = options.before.display().to_string();
    let after_label = options.after.display().to_string();
    let code = if options.check && changes.has_changes() {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    };

    let text = if options.json {
        let mut line = report_json(&before_label, &after_label, &changes).to_string();
        line.push('\n');
        line
    } else {
        render::render(&before_label, &after_label, &changes)
    };
    (code, Output::Stdout(text))
}

fn fail(error: String, wants_json: bool) -> (ExitCode, Output) {
    if wants_json {
        let payload = json!({
            "version": FORMAT_VERSION,
            "ok": false,
            "error": error,
        });
        (ExitCode::from(2), Output::Stdout(format!("{payload}\n")))
    } else {
        (ExitCode::from(2), Output::Stderr(error))
    }
}

fn report_json(before: &str, after: &str, changes: &Changes) -> Value {
    let s = &changes.summary;
    json!({
        "version": FORMAT_VERSION,
        "ok": true,
        "schema": SEMANTIC_SCHEMA,
        "before": before,
        "after": after,
        "changed": changes.has_changes(),
        "summary": {
            "total": s.total,
            "added": s.added,
            "removed": s.removed,
            "changed": s.changed,
            "resized": s.resized,
            "moved": s.moved,
            "omitted": s.omitted,
            "redacted": s.redacted,
        },
        "changes": changes.list,
        "changes_omitted": changes.omitted,
        "moved": changes.moved,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn semantic_node(
        role: &str,
        id: Option<&str>,
        name: Option<&str>,
        children: Vec<Value>,
    ) -> Value {
        json!({
            "automation_id": id,
            "role": role,
            "name": name,
            "description": null,
            "value": null,
            "range": null,
            "text": null,
            "table": null,
            "live": "off",
            "focused": false,
            "enabled": true,
            "read_only": false,
            "invalid": false,
            "busy": false,
            "modal": false,
            "selected": null,
            "expanded": null,
            "checked": null,
            "level": null,
            "bounds": { "x": 0, "y": 0, "w": 20, "h": 1 },
            "clipped_bounds": { "x": 0, "y": 0, "w": 20, "h": 1 },
            "in_view": true,
            "actionable": false,
            "actions": [],
            "overlay_order": null,
            "truncated": [],
            "children": children,
        })
    }

    fn semantic_snapshot(generation: u64, children: Vec<Value>) -> Value {
        let mut root = semantic_node("application", None, None, children);
        root["bounds"] = json!({ "x": 0, "y": 0, "w": 80, "h": 24 });
        root["clipped_bounds"] = json!({ "x": 0, "y": 0, "w": 80, "h": 24 });
        json!({
            "schema": SEMANTIC_SCHEMA,
            "generation": generation,
            "viewport": { "x": 0, "y": 0, "w": 80, "h": 24 },
            "root": root,
        })
    }

    fn run_cli(args: &[&str]) -> (ExitCode, String, bool) {
        let os: Vec<OsString> = args.iter().map(OsString::from).collect();
        let wants_json = args
            .iter()
            .take_while(|a| **a != "--")
            .any(|a| *a == "--json");
        let (code, output) = execute(&os, wants_json);
        match output {
            Output::Stdout(text) => (code, text, true),
            Output::Stderr(text) => (code, text, false),
        }
    }

    #[test]
    fn identical_snapshots_across_generations_report_no_changes_and_pass_check() {
        let dir = tempfile::tempdir().unwrap();
        let before = dir.path().join("before.json");
        let after = dir.path().join("after.json");
        let btn = semantic_node("button", Some("save"), Some("Save"), vec![]);
        fs::write(&before, semantic_snapshot(1, vec![btn.clone()]).to_string()).unwrap();
        fs::write(&after, semantic_snapshot(7, vec![btn]).to_string()).unwrap();

        let (code, text, is_stdout) =
            run_cli(&[before.to_str().unwrap(), after.to_str().unwrap(), "--check"]);
        assert_eq!(code, ExitCode::SUCCESS);
        assert!(is_stdout);
        assert!(text.contains("No semantic changes"), "{text}");

        let (code, raw, _) = run_cli(&[
            before.to_str().unwrap(),
            after.to_str().unwrap(),
            "--json",
            "--check",
        ]);
        assert_eq!(code, ExitCode::SUCCESS);
        let parsed: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed["version"], 1);
        assert_eq!(parsed["ok"], true);
        assert_eq!(parsed["changed"], false);
        assert_eq!(parsed["changes"], json!([]));
    }

    #[test]
    fn unique_automation_id_tracks_reordered_reparented_and_role_changed_controls() {
        let mut a_before = semantic_node("button", Some("alpha"), Some("Alpha"), vec![]);
        a_before["bounds"] = json!({ "x": 0, "y": 1, "w": 10, "h": 1 });
        a_before["clipped_bounds"] = a_before["bounds"].clone();
        a_before["focused"] = json!(true);
        let mut b_before = semantic_node("button", Some("beta"), Some("Beta"), vec![]);
        b_before["bounds"] = json!({ "x": 0, "y": 2, "w": 10, "h": 1 });
        b_before["clipped_bounds"] = b_before["bounds"].clone();
        let before = semantic_snapshot(
            1,
            vec![
                semantic_node("group", None, Some("Left"), vec![a_before]),
                semantic_node("group", None, Some("Right"), vec![b_before]),
            ],
        );

        // Move #alpha into Right before #beta, change its role and unfocus it.
        let mut a_after = semantic_node("toggle_button", Some("alpha"), Some("Alpha"), vec![]);
        a_after["bounds"] = json!({ "x": 20, "y": 1, "w": 10, "h": 1 });
        a_after["clipped_bounds"] = a_after["bounds"].clone();
        a_after["focused"] = json!(false);
        let mut b_after = semantic_node("button", Some("beta"), Some("Beta"), vec![]);
        b_after["bounds"] = json!({ "x": 20, "y": 2, "w": 10, "h": 1 });
        b_after["clipped_bounds"] = b_after["bounds"].clone();
        let after = semantic_snapshot(
            2,
            vec![
                semantic_node("group", None, Some("Left"), vec![]),
                semantic_node("group", None, Some("Right"), vec![b_after, a_after]),
            ],
        );

        let changes = compare::compare(&before, &after);
        assert_eq!(changes.summary.added, 0, "{:?}", changes.list);
        assert_eq!(changes.summary.removed, 0, "{:?}", changes.list);
        let alpha = changes
            .list
            .iter()
            .find(|c| c["id"] == "alpha")
            .expect("alpha change");
        assert_eq!(alpha["change"], "changed");
        assert_eq!(alpha["fields"]["role"]["before"], "button");
        assert_eq!(alpha["fields"]["role"]["after"], "toggle_button");
        assert_eq!(alpha["fields"]["focused"]["before"], true);
        assert_eq!(alpha["fields"]["focused"]["after"], false);
        assert!(alpha["fields"].get("bounds").is_some());
    }

    #[test]
    fn anonymous_collection_rows_are_handled_conservatively() {
        let row = |name: &str| semantic_node("list_item", None, Some(name), vec![]);
        let before = semantic_snapshot(
            1,
            vec![semantic_node(
                "list",
                Some("items"),
                None,
                vec![row("Alpha"), row("Beta")],
            )],
        );
        let after = semantic_snapshot(
            2,
            vec![semantic_node(
                "list",
                Some("items"),
                None,
                vec![row("Beta"), row("Gamma")],
            )],
        );
        let changes = compare::compare(&before, &after);
        let pairs: Vec<_> = changes
            .list
            .iter()
            .map(|c| (c["change"].as_str().unwrap(), c["name"].as_str().unwrap()))
            .collect();
        assert_eq!(pairs, [("removed", "Alpha"), ("added", "Gamma")]);
    }

    #[test]
    fn list_transfers_and_replaced_records_are_not_renames() {
        let boards = |done: bool| {
            let item = semantic_node("list_item", None, Some("Buy milk"), vec![]);
            let list = |id, contains: bool| {
                semantic_node(
                    "list",
                    Some(id),
                    None,
                    if contains { vec![item.clone()] } else { vec![] },
                )
            };
            semantic_snapshot(1, vec![list("todo", !done), list("done", done)])
        };
        let row = |id: &str| {
            let mut item = semantic_node("row", None, Some("Alice"), vec![]);
            item["table"] = json!({"row_id": id});
            semantic_snapshot(
                1,
                vec![semantic_node("table", Some("users"), None, vec![item])],
            )
        };
        for (old, new) in [(boards(false), boards(true)), (row("a"), row("b"))] {
            let changes = compare::compare(&old, &new);
            assert_eq!(changes.list[0]["change"], "removed");
            assert_eq!(changes.list[1]["change"], "added");
        }
    }

    #[test]
    fn losing_visible_cells_is_more_than_an_anonymous_move() {
        let button = |visible: u16| {
            let mut save = semantic_node("button", None, Some("Save changes"), vec![]);
            save["clipped_bounds"]["w"] = json!(visible);
            semantic_snapshot(1, vec![save])
        };
        let changes = compare::compare(&button(18), &button(4));
        assert_eq!(changes.list[0]["fields"]["clipped_bounds"]["after"]["w"], 4);
        assert_eq!(changes.moved, 0);
    }

    #[test]
    fn table_row_id_preserves_row_identity_when_reordered() {
        let mut r1 = semantic_node("row", None, Some("Alice"), vec![]);
        r1["table"] = json!({"row_count": 2, "column_count": 1, "row": 0, "column": null, "row_id": "u-1", "column_id": null, "sort": null});
        let mut r2 = semantic_node("row", None, Some("Bob"), vec![]);
        r2["table"] = json!({"row_count": 2, "column_count": 1, "row": 1, "column": null, "row_id": "u-2", "column_id": null, "sort": null});
        let before = semantic_snapshot(
            1,
            vec![semantic_node(
                "table",
                Some("users"),
                None,
                vec![r1.clone(), r2.clone()],
            )],
        );

        // Reorder and rename Alice -> Alice (admin) while keeping row_id "u-1".
        r1["name"] = json!("Alice (admin)");
        r1["table"]["row"] = json!(1);
        r2["table"]["row"] = json!(0);
        let after = semantic_snapshot(
            2,
            vec![semantic_node("table", Some("users"), None, vec![r2, r1])],
        );

        let changes = compare::compare(&before, &after);
        assert_eq!(changes.summary.added, 0);
        assert_eq!(changes.summary.removed, 0);
        let alice = changes
            .list
            .iter()
            .find(|c| c["name"] == "Alice (admin)")
            .expect("alice changed");
        assert_eq!(alice["fields"]["name"]["before"], "Alice");
    }

    #[test]
    fn covering_a_control_is_a_change_but_an_older_snapshot_is_not() {
        let snapshot = |covered: Value| {
            let mut save = semantic_node("button", Some("save"), Some("Save"), vec![]);
            save["covered"] = covered;
            if save["covered"].is_null() {
                save.as_object_mut().unwrap().remove("covered");
            }
            semantic_snapshot(1, vec![save])
        };
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name).to_str().unwrap().to_owned();
        let names = ["old", "clear", "covered", "bad"].map(path);
        let values = [Value::Null, json!(false), json!(true), json!("yes")];
        for (name, covered) in names.iter().zip(values) {
            fs::write(name, snapshot(covered).to_string()).unwrap();
        }
        let [old, clear, covered, bad] = &names;
        let diff = |before: &str, after: &str| {
            let (code, raw, _) = run_cli(&[before, after, "--json", "--check"]);
            (code, serde_json::from_str::<Value>(&raw).unwrap())
        };
        for (before, after) in [(old, clear), (clear, old), (old, old)] {
            let (code, report) = diff(before, after);
            assert_eq!(code, ExitCode::SUCCESS, "{report}");
        }
        for before in [old, clear] {
            let (code, report) = diff(before, covered);
            assert_eq!(code, ExitCode::from(1));
            let change = &report["changes"][0]["fields"]["covered"];
            assert_eq!(*change, json!({"before": false, "after": true}), "{report}");
        }
        assert_eq!(diff(clear, bad).0, ExitCode::from(2));
    }

    #[test]
    fn focus_value_text_layout_visibility_and_action_state_changes_are_reported() {
        let mut before_btn = semantic_node("button", Some("submit"), Some("Submit"), vec![]);
        before_btn["focused"] = json!(true);
        before_btn["enabled"] = json!(true);
        before_btn["actionable"] = json!(true);
        before_btn["actions"] = json!(["focus", "press"]);
        before_btn["in_view"] = json!(true);
        before_btn["bounds"] = json!({ "x": 0, "y": 5, "w": 20, "h": 1 });
        before_btn["clipped_bounds"] = json!({ "x": 0, "y": 5, "w": 20, "h": 1 });

        let mut after_btn = before_btn.clone();
        after_btn["focused"] = json!(false);
        after_btn["enabled"] = json!(false);
        after_btn["actionable"] = json!(false);
        after_btn["actions"] = json!([]);
        after_btn["clipped_bounds"] = json!({ "x": 0, "y": 5, "w": 10, "h": 1 });

        let mut before_doc = semantic_node("text_box", Some("editor"), Some("Notes"), vec![]);
        before_doc["text"] = json!({
            "line_count": 1,
            "first_line": 0,
            "lines": [{"text": "hello", "marker": null, "soft_wrapped": false, "bounds": null}],
            "caret": {"line": 0, "character": 5},
            "selection_anchor": null,
            "read_only": false,
            "multiline": true
        });
        let mut after_doc = before_doc.clone();
        after_doc["text"]["lines"][0]["text"] = json!("hello world");
        after_doc["text"]["caret"] = json!({"line": 0, "character": 11});
        after_doc["text"]["selection_anchor"] = json!({"line": 0, "character": 6});

        let before = semantic_snapshot(1, vec![before_btn, before_doc]);
        let after = semantic_snapshot(2, vec![after_btn, after_doc]);

        let dir = tempfile::tempdir().unwrap();
        let before_path = dir.path().join("before.json");
        let after_path = dir.path().join("after.json");
        fs::write(&before_path, before.to_string()).unwrap();
        fs::write(&after_path, after.to_string()).unwrap();

        let (code, raw, _) = run_cli(&[
            before_path.to_str().unwrap(),
            after_path.to_str().unwrap(),
            "--json",
            "--check",
        ]);
        assert_eq!(code, ExitCode::from(1));
        let report: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(report["ok"], true);
        assert_eq!(report["changed"], true);

        let submit = report["changes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == "submit")
            .unwrap();
        for key in [
            "focused",
            "enabled",
            "actionable",
            "actions",
            "clipped_bounds",
        ] {
            assert!(
                submit["fields"].get(key).is_some(),
                "missing {key}: {submit}"
            );
        }

        let editor = report["changes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == "editor")
            .unwrap();
        for key in ["text", "caret", "selection_anchor"] {
            assert!(
                editor["fields"].get(key).is_some(),
                "missing {key}: {editor}"
            );
        }
    }

    #[test]
    fn sensitive_and_masked_values_are_redacted_in_json_and_human_output() {
        let mut pw_before = semantic_node("text_box", Some("pw"), Some("Password"), vec![]);
        pw_before["value"] = json!({"text": "hunter2", "sensitivity": "masked"});
        pw_before["text"] = json!({
            "line_count": 1,
            "first_line": 0,
            "lines": [{"text": "hunter2", "marker": null, "soft_wrapped": false, "bounds": null}],
            "caret": {"line": 0, "character": 7},
            "selection_anchor": null,
            "read_only": false,
            "multiline": false
        });
        let mut pw_after = pw_before.clone();
        pw_after["value"]["text"] = json!("correct-horse");
        pw_after["text"]["lines"][0]["text"] = json!("correct-horse");
        pw_after["text"]["caret"] = json!({"line": 0, "character": 13});

        // Sensitive container redacts descendant values and descriptions too.
        let mut vault_before = semantic_node("group", Some("vault"), Some("Vault"), vec![]);
        vault_before["value"] = json!({"text": null, "sensitivity": "sensitive"});
        let mut token_after = semantic_node("text", Some("token"), Some("API Token"), vec![]);
        token_after["value"] = json!({"text": "sk-live-secret-999", "sensitivity": "public"});
        token_after["description"] = json!("token sk-live-secret-999 expired");
        let mut vault_after = vault_before.clone();
        vault_after["children"] = json!([token_after]);

        let before = semantic_snapshot(1, vec![pw_before, vault_before]);
        let after = semantic_snapshot(2, vec![pw_after, vault_after]);

        let dir = tempfile::tempdir().unwrap();
        let before_path = dir.path().join("before.json");
        let after_path = dir.path().join("after.json");
        fs::write(&before_path, before.to_string()).unwrap();
        fs::write(&after_path, after.to_string()).unwrap();

        for extra in [&[][..], &["--json"][..]] {
            let mut args = vec![before_path.to_str().unwrap(), after_path.to_str().unwrap()];
            args.extend_from_slice(extra);
            let (code, text, _) = run_cli(&args);
            assert_eq!(code, ExitCode::SUCCESS);
            for secret in ["hunter2", "correct-horse", "sk-live-secret-999"] {
                assert!(!text.contains(secret), "leaked {secret} in {text}");
            }
            assert!(text.contains("(redacted)"), "{text}");
        }
    }

    #[test]
    fn unrelated_and_ui_snapshot_files_are_rejected_not_equal() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.json");
        let b = dir.path().join("b.json");

        // Two identical empty objects must fail validation instead of reporting equal.
        fs::write(&a, "{}").unwrap();
        fs::write(&b, "{}").unwrap();
        let (code, raw, _) = run_cli(&[a.to_str().unwrap(), b.to_str().unwrap(), "--json"]);
        assert_eq!(code, ExitCode::from(2));
        let parsed: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed["version"], 1);
        assert_eq!(parsed["ok"], false);
        assert!(
            parsed["error"]
                .as_str()
                .unwrap()
                .contains("tui-lipan.semantic/2")
        );

        // Two UiSnapshot JSON files (from TUI_LIPAN_SNAPSHOT) get a specific hint.
        let ui_snap = json!({
            "viewport": {"x": 0, "y": 0, "w": 100, "h": 30},
            "focus_key": null,
            "hover_key": null,
            "grid": "",
            "widgets": []
        });
        fs::write(&a, ui_snap.to_string()).unwrap();
        fs::write(&b, ui_snap.to_string()).unwrap();
        let (code, err, is_stdout) = run_cli(&[a.to_str().unwrap(), b.to_str().unwrap()]);
        assert_eq!(code, ExitCode::from(2));
        assert!(!is_stdout);
        assert!(err.contains("TUI_LIPAN_SNAPSHOT"), "{err}");

        // Duplicate automation IDs are rejected.
        let dup = semantic_snapshot(
            1,
            vec![
                semantic_node("button", Some("same"), Some("A"), vec![]),
                semantic_node("button", Some("same"), Some("B"), vec![]),
            ],
        );
        fs::write(&a, dup.to_string()).unwrap();
        fs::write(&b, dup.to_string()).unwrap();
        let (code, err, _) = run_cli(&[a.to_str().unwrap(), b.to_str().unwrap()]);
        assert_eq!(code, ExitCode::from(2));
        assert!(err.contains("duplicate automation_id"), "{err}");
    }

    #[test]
    fn changes_and_control_characters_are_bounded_and_sanitized() {
        let before = semantic_snapshot(1, vec![]);
        let added: Vec<_> = (0..220)
            .map(|i| {
                let id = format!("btn-{i}");
                let name = format!("Item {i} \x1b[31mred");
                semantic_node("button", Some(&id), Some(&name), vec![])
            })
            .collect();
        let after = semantic_snapshot(2, added);

        let changes = compare::compare(&before, &after);
        assert_eq!(changes.list.len(), compare::MAX_CHANGES);
        assert_eq!(changes.omitted, 20);
        assert_eq!(changes.summary.total, 220);
        assert_eq!(changes.summary.added, 220);

        let rendered = render::render("before.json", "after.json", &changes);
        assert!(
            !rendered.contains('\x1b'),
            "control char leaked: {rendered}"
        );
        assert!(
            rendered.contains("20 further changes omitted"),
            "{rendered}"
        );
    }
}
