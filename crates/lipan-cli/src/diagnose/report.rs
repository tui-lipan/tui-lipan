//! JSON report construction and compact human rendering for `lipan diagnose`.
use std::collections::BTreeMap;
use std::fmt::Write;

use serde_json::{Value, json};

/// Maximum issues printed per viewport in human output; `--json` always keeps all.
const MAX_HUMAN_ISSUES_PER_RUN: usize = 50;

pub(super) struct RunResult {
    pub viewport: String,
    pub elapsed_ms: u128,
    pub issues: Vec<Value>,
    pub error: Option<String>,
}

pub(super) fn is_warning(issue: &Value) -> bool {
    issue["severity"].as_str() == Some("warning")
}

pub(super) fn count_issues(issues: &[Value]) -> (usize, usize) {
    let mut errors = 0;
    let mut warnings = 0;
    for issue in issues {
        if is_warning(issue) {
            warnings += 1;
        } else {
            errors += 1;
        }
    }
    (errors, warnings)
}

pub(super) fn run_ok(run: &RunResult, strict: bool) -> bool {
    if run.error.is_some() {
        return false;
    }
    let (errors, warnings) = count_issues(&run.issues);
    errors == 0 && (!strict || warnings == 0)
}

#[derive(Default)]
struct CodeSummary {
    count: usize,
    viewports: Vec<String>,
}

pub(super) fn build_report(runs: &[RunResult], strict: bool, top_error: Option<&str>) -> Value {
    let mut run_values = Vec::with_capacity(runs.len());
    let mut total_errors = 0usize;
    let mut total_warnings = 0usize;
    let mut failing_viewports = Vec::new();
    let mut passing_viewports = Vec::new();
    let mut by_code: BTreeMap<String, BTreeMap<&str, CodeSummary>> = BTreeMap::new();

    for run in runs {
        let ok = run_ok(run, strict);
        if ok {
            passing_viewports.push(run.viewport.clone());
        } else {
            failing_viewports.push(run.viewport.clone());
        }

        let (errors, warnings) = count_issues(&run.issues);
        total_errors += errors;
        total_warnings += warnings;

        for issue in &run.issues {
            let code = issue["code"].as_str().unwrap_or("unknown").to_owned();
            let severity = if is_warning(issue) {
                "warning"
            } else {
                "error"
            };
            let entry = by_code
                .entry(code)
                .or_default()
                .entry(severity)
                .or_default();
            entry.count += 1;
            if entry.viewports.last().map(String::as_str) != Some(run.viewport.as_str())
                && !entry.viewports.contains(&run.viewport)
            {
                entry.viewports.push(run.viewport.clone());
            }
        }

        run_values.push(json!({
            "viewport": run.viewport,
            "ok": ok,
            "elapsed_ms": run.elapsed_ms,
            "issues": run.issues,
            "error": run.error,
        }));
    }

    let by_code: BTreeMap<_, BTreeMap<_, _>> = by_code
        .into_iter()
        .map(|(code, levels)| {
            let levels = levels
                .into_iter()
                .map(|(severity, info)| {
                    (
                        severity,
                        json!({"count":info.count, "viewports":info.viewports}),
                    )
                })
                .collect();
            (code, levels)
        })
        .collect();
    let overall_ok = top_error.is_none() && !runs.is_empty() && failing_viewports.is_empty();
    json!({
        "version": 1,
        "ok": overall_ok,
        "strict": strict,
        "error": top_error,
        "runs": run_values,
        "summary": {
            "failing_viewports": failing_viewports,
            "passing_viewports": passing_viewports,
            "errors": total_errors,
            "warnings": total_warnings,
            "by_code": by_code,
        },
    })
}

pub(super) fn render_run(run: &RunResult, strict: bool) -> String {
    let mut out = String::new();
    let ok = run_ok(run, strict);
    let mark = if ok { "✓" } else { "✗" };
    let (errors, warnings) = count_issues(&run.issues);

    if run.error.is_some() && run.issues.is_empty() {
        let _ = writeln!(
            out,
            "  {mark} {}  error  ·  {} ms",
            run.viewport, run.elapsed_ms
        );
    } else {
        let strict_note = if strict && run.error.is_none() && errors == 0 && warnings > 0 {
            " (--strict)"
        } else {
            ""
        };
        let _ = writeln!(
            out,
            "  {mark} {}  {}{strict_note}  ·  {} ms",
            run.viewport,
            issue_counts_label(errors, warnings),
            run.elapsed_ms
        );
    }

    if let Some(error) = &run.error {
        let _ = writeln!(out, "    ✗ {error}");
    }

    for issue in run.issues.iter().take(MAX_HUMAN_ISSUES_PER_RUN) {
        write_issue(&mut out, issue);
    }
    let hidden = run.issues.len().saturating_sub(MAX_HUMAN_ISSUES_PER_RUN);
    if hidden > 0 {
        let _ = writeln!(
            out,
            "    … {hidden} more {} (use --json for full output)",
            plural(hidden, "issue", "issues")
        );
    }
    sanitize(out)
}

pub(super) fn render_summary(report: &Value) -> String {
    let mut out = String::new();
    let summary = &report["summary"];
    let failing = array_len(&summary["failing_viewports"]);
    let passing = array_len(&summary["passing_viewports"]);
    let total = failing + passing;
    let errors = summary["errors"].as_u64().unwrap_or(0) as usize;
    let warnings = summary["warnings"].as_u64().unwrap_or(0) as usize;
    let strict = report["strict"] == true;
    let top_error = report["error"].as_str();

    if total > 1 || top_error.is_some() {
        if total > 0 {
            let _ = writeln!(out);
            let strict_note = if strict { " (--strict)" } else { "" };
            let _ = writeln!(
                out,
                "  Summary  {passing}/{total} viewports passed · {}{strict_note}",
                issue_counts_label(errors, warnings)
            );

            let failing_text = join_strings(&summary["failing_viewports"]);
            if !failing_text.is_empty() {
                let _ = writeln!(out, "  Failing viewports  {failing_text}");
            }
            let passing_text = join_strings(&summary["passing_viewports"]);
            if !passing_text.is_empty() && !failing_text.is_empty() {
                let _ = writeln!(out, "  Passing viewports  {passing_text}");
            }

            if let Some(codes) = summary["by_code"].as_object()
                && !codes.is_empty()
            {
                let _ = writeln!(out, "  Issues by code:");
                for (code, levels) in codes {
                    for severity in ["error", "warning"] {
                        let info = &levels[severity];
                        let Some(count) = info["count"].as_u64() else {
                            continue;
                        };
                        let viewports = join_strings(&info["viewports"]);
                        let _ = writeln!(
                            out,
                            "    {code} ({severity}): {count} {} at {viewports}",
                            plural(count as usize, "occurrence", "occurrences")
                        );
                    }
                }
            }
        }
        if let Some(error) = top_error {
            let _ = writeln!(out, "  ✗ {error}");
        }
    }
    sanitize(out)
}

fn write_issue(out: &mut String, issue: &Value) {
    let warning = is_warning(issue);
    let mark = if warning { "!" } else { "✗" };
    let severity = issue["severity"].as_str().unwrap_or("error");
    let code = issue["code"].as_str().unwrap_or("unknown");

    let mut line = format!("    {mark} [{severity}] {code}");
    let target = format_target(issue);
    if !target.is_empty() {
        let _ = write!(line, "  {target}");
    }
    if let Some(source) = format_source(&issue["source"]) {
        let _ = write!(line, "  {source}");
    }
    let geometry = format_geometry(&issue["bounds"], &issue["clipped_bounds"]);
    if !geometry.is_empty() {
        let _ = write!(line, "  {geometry}");
    }
    if let Some(message) = issue["message"].as_str().filter(|m| !m.is_empty()) {
        let _ = write!(line, "  ·  {message}");
    }
    let _ = writeln!(out, "{line}");
}

fn format_target(issue: &Value) -> String {
    let role = issue["role"].as_str().filter(|s| !s.is_empty());
    let id = issue["id"].as_str().filter(|s| !s.is_empty());
    match (role, id) {
        (Some(role), Some(id)) => format!("{role} #{id}"),
        (Some(role), None) => match issue["name"].as_str() {
            Some(name) => format!("{role} {name:?}"),
            None => role.to_owned(),
        },
        (None, Some(id)) => format!("#{id}"),
        (None, None) => String::new(),
    }
}

fn format_source(source: &Value) -> Option<String> {
    let file = source["file"].as_str().filter(|s| !s.is_empty())?;
    match source["line"].as_u64() {
        Some(line) => Some(format!("{file}:{line}")),
        None => Some(file.to_owned()),
    }
}

fn format_rect(rect: &Value) -> Option<String> {
    let w = rect["w"].as_u64()?;
    let h = rect["h"].as_u64()?;
    match (rect["x"].as_i64(), rect["y"].as_i64()) {
        (Some(x), Some(y)) => Some(format!("{x},{y} {w}x{h}")),
        _ => Some(format!("{w}x{h}")),
    }
}

fn format_geometry(bounds: &Value, clipped: &Value) -> String {
    let Some(bounds_text) = format_rect(bounds) else {
        return String::new();
    };
    if clipped != bounds
        && let (Some(cw), Some(ch)) = (clipped["w"].as_u64(), clipped["h"].as_u64())
    {
        return format!("{bounds_text} (visible {cw}x{ch})");
    }
    bounds_text
}

fn issue_counts_label(errors: usize, warnings: usize) -> String {
    format!(
        "{errors} {}, {warnings} {}",
        plural(errors, "error", "errors"),
        plural(warnings, "warning", "warnings")
    )
}

fn plural<'a>(count: usize, singular: &'a str, plural: &'a str) -> &'a str {
    if count == 1 { singular } else { plural }
}

fn array_len(value: &Value) -> usize {
    value.as_array().map_or(0, Vec::len)
}

fn join_strings(value: &Value) -> String {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join(", ")
}

/// Keep app-sourced IDs, messages and errors from injecting terminal control
/// sequences.
fn sanitize(text: String) -> String {
    text.replace(|c: char| c.is_control() && c != '\n', "\u{fffd}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn issue(code: &str, severity: &str, id: Option<&str>, role: &str, message: &str) -> Value {
        json!({
            "code": code,
            "severity": severity,
            "id": id,
            "role": role,
            "message": message,
            "bounds": {"x": 34, "y": 10, "w": 12, "h": 1},
            "clipped_bounds": {"x": 34, "y": 10, "w": 6, "h": 1},
        })
    }

    #[test]
    fn warnings_pass_by_default_and_fail_under_strict() {
        let runs = vec![RunResult {
            viewport: "80x24".into(),
            elapsed_ms: 25,
            issues: vec![issue(
                "tight_label",
                "warning",
                Some("save"),
                "button",
                "label is tight",
            )],
            error: None,
        }];

        let relaxed = build_report(&runs, false, None);
        assert_eq!(relaxed["version"], 1);
        assert_eq!(relaxed["ok"], true);
        assert_eq!(relaxed["strict"], false);
        assert_eq!(relaxed["runs"][0]["ok"], true);
        assert_eq!(relaxed["summary"]["passing_viewports"], json!(["80x24"]));
        assert_eq!(relaxed["summary"]["failing_viewports"], json!([]));
        assert_eq!(relaxed["summary"]["warnings"], 1);
        assert_eq!(relaxed["summary"]["errors"], 0);

        let strict = build_report(&runs, true, None);
        assert_eq!(strict["ok"], false);
        assert_eq!(strict["strict"], true);
        assert_eq!(strict["runs"][0]["ok"], false);
        assert_eq!(strict["summary"]["failing_viewports"], json!(["80x24"]));
        assert!(render_run(&runs[0], true).contains("(--strict)"));
    }

    #[test]
    fn sweep_report_aggregates_failing_dimensions_codes_and_optional_source() {
        let mut sourced = issue(
            "clipped_control",
            "error",
            Some("submit"),
            "button",
            "clipped",
        );
        sourced["source"] = json!({"file": "src/ui.rs", "line": 42});
        let mut file_only = issue("clipped_control", "error", None, "text", "also clipped");
        file_only["source"] = json!({"file": "src/footer.rs"});

        let runs = vec![
            RunResult {
                viewport: "40x24".into(),
                elapsed_ms: 40,
                issues: vec![
                    sourced,
                    file_only,
                    issue(
                        "narrow_input",
                        "warning",
                        Some("draft"),
                        "text_box",
                        "narrow",
                    ),
                ],
                error: Some("step 1 (The draft fits): min_width expected at least 20".into()),
            },
            RunResult {
                viewport: "50x24".into(),
                elapsed_ms: 35,
                issues: vec![],
                error: Some("step 2 (Click add): target is outside the viewport".into()),
            },
            RunResult {
                viewport: "60x24".into(),
                elapsed_ms: 30,
                issues: vec![
                    json!({"code": "clipped_control", "severity": "warning", "role": "button", "name": "Save"}),
                ],
                error: None,
            },
        ];

        let report = build_report(&runs, false, None);
        assert_eq!(report["ok"], false);
        assert_eq!(report["summary"]["errors"], 2);
        assert_eq!(report["summary"]["warnings"], 2);
        assert_eq!(
            report["summary"]["failing_viewports"],
            json!(["40x24", "50x24"])
        );
        assert_eq!(report["summary"]["passing_viewports"], json!(["60x24"]));
        assert_eq!(
            report["summary"]["by_code"]["clipped_control"],
            json!({"error":{"count": 2, "viewports": ["40x24"]}, "warning":{"count": 1, "viewports": ["60x24"]}})
        );
        assert_eq!(
            report["summary"]["by_code"]["narrow_input"],
            json!({"warning": {"count": 1, "viewports": ["40x24"]}})
        );

        let rendered_run = render_run(&runs[0], false);
        assert!(rendered_run.contains("✗ 40x24  2 errors, 1 warning"));
        assert!(rendered_run.contains("step 1 (The draft fits)"));
        assert!(
            rendered_run
                .contains("button #submit  src/ui.rs:42  34,10 12x1 (visible 6x1)  ·  clipped")
        );
        assert!(
            rendered_run.contains("text  src/footer.rs  34,10 12x1 (visible 6x1)  ·  also clipped")
        );

        assert!(render_run(&runs[2], false).contains(r#"button "Save""#));
        let rendered_summary = render_summary(&report);
        assert!(rendered_summary.contains("clipped_control (warning): 1 occurrence at 60x24"));
        assert!(rendered_summary.contains("1/3 viewports passed"));
        assert!(rendered_summary.contains("Failing viewports  40x24, 50x24"));
        assert!(rendered_summary.contains("Passing viewports  60x24"));
        assert!(rendered_summary.contains("clipped_control (error): 2 occurrences at 40x24"));
    }

    #[test]
    fn top_level_errors_and_control_characters_are_handled_safely() {
        let error_report = build_report(&[], false, Some("build failed"));
        assert_eq!(error_report["version"], 1);
        assert_eq!(error_report["ok"], false);
        assert_eq!(error_report["error"], "build failed");
        assert_eq!(error_report["runs"], json!([]));
        assert_eq!(error_report["summary"]["failing_viewports"], json!([]));

        let mut dirty_issue = issue(
            "clipped_control",
            "error",
            Some("bad\x1b[31mid"),
            "button",
            "msg\x07alert",
        );
        dirty_issue["source"] = json!({"file": "src/\x1b[32mapp.rs", "line": 7});
        let dirty = RunResult {
            viewport: "80x24".into(),
            elapsed_ms: 10,
            issues: vec![dirty_issue],
            error: None,
        };
        let rendered = render_run(&dirty, false);
        assert!(!rendered.contains('\x1b'));
        assert!(!rendered.contains('\x07'));
        assert!(rendered.contains('\u{fffd}'));
    }
}
