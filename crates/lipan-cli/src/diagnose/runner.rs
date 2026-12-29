//! Headless execution loop for `lipan diagnose` on Unix.
use std::ffi::OsString;
use std::io::{self, Write};
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use serde_json::Value;

use super::accessibility;
use super::report::{self, RunResult};
use super::rules;
use crate::verify::assertions;
use crate::verify::scenario::{Operation, Step};
use crate::verify::session::{Fault, Session};

pub(super) struct SweepOutcome {
    pub runs: Vec<RunResult>,
    pub cancelled: bool,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn run_viewports(
    executable: &Path,
    app_args: &[OsString],
    viewports: &[String],
    steps: &[Step],
    strict: bool,
    audit_accessibility: bool,
    quiet: bool,
    cancel: &AtomicBool,
) -> io::Result<SweepOutcome> {
    let mut runs = Vec::with_capacity(viewports.len());
    let mut cancelled = false;

    for viewport in viewports {
        if cancel.load(Ordering::Relaxed) {
            cancelled = true;
            break;
        }
        let result = diagnose_one(
            executable,
            app_args,
            viewport,
            steps,
            audit_accessibility,
            cancel,
        );
        if cancel.load(Ordering::Relaxed) {
            cancelled = true;
            break;
        }
        if !quiet {
            let text = report::render_run(&result, strict);
            let mut out = io::stdout().lock();
            out.write_all(text.as_bytes())?;
            out.flush()?;
        }
        runs.push(result);
    }

    Ok(SweepOutcome { runs, cancelled })
}

fn diagnose_one(
    executable: &Path,
    app_args: &[OsString],
    viewport: &str,
    steps: &[Step],
    audit_accessibility: bool,
    cancel: &AtomicBool,
) -> RunResult {
    let started = Instant::now();
    let (issues, error) = run_session(
        executable,
        app_args,
        viewport,
        steps,
        audit_accessibility,
        cancel,
    );
    RunResult {
        viewport: viewport.to_owned(),
        elapsed_ms: started.elapsed().as_millis(),
        issues,
        error,
    }
}

struct StepFailure {
    message: String,
    snapshot: Option<Value>,
    alive: bool,
}

fn run_session(
    executable: &Path,
    app_args: &[OsString],
    viewport: &str,
    steps: &[Step],
    audit_accessibility: bool,
    cancel: &AtomicBool,
) -> (Vec<Value>, Option<String>) {
    let mut app = match Session::start(executable, app_args, viewport, cancel, Stdio::null()) {
        Ok(app) => app,
        Err(error) => return (Vec::new(), Some(error)),
    };

    let (mut error, captured, mut alive) = match replay_steps(&mut app, steps, cancel) {
        Ok(()) => (None, None, true),
        Err(fail) => (Some(fail.message), fail.snapshot, fail.alive),
    };

    let mut issues = Vec::new();
    if alive && !cancel.load(Ordering::Relaxed) {
        let snapshot = match captured {
            Some(snapshot) => Ok(snapshot),
            None => take_snapshot(&mut app, cancel).map_err(|(err, still_alive)| {
                alive = still_alive;
                err
            }),
        };
        match snapshot {
            Ok(snapshot) => {
                issues = rules::analyze(&snapshot);
                if audit_accessibility {
                    issues.extend(accessibility::analyze_for_diagnose(&snapshot, &issues));
                    issues.sort_by_key(|finding| finding["severity"] != "error");
                }
                add_sources(&mut app, &mut issues, cancel);
            }
            Err(_) if app.fault() == Some(Fault::Refused("DUPLICATE_AUTOMATION_ID")) => {
                issues.push(serde_json::json!({
                    "severity": "error",
                    "code": "duplicate_automation_id",
                    "message": "The app cannot capture this screen because controls share an automation ID. Give each a unique ID.",
                    "role": "application", "id": app.duplicate_id(), "bounds": null, "clipped_bounds": null,
                }));
            }
            Err(snap_err) if error.is_none() => error = Some(snap_err),
            Err(_) => {}
        }
    }

    if alive
        && !cancel.load(Ordering::Relaxed)
        && let Err(finish_err) = app.finish()
        && error.is_none()
    {
        error = Some(finish_err);
    }
    (issues, error)
}

fn replay_steps(
    app: &mut Session<'_>,
    steps: &[Step],
    cancel: &AtomicBool,
) -> Result<(), StepFailure> {
    for (index, step) in steps.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Err(StepFailure {
                message: "diagnosis cancelled".into(),
                snapshot: None,
                alive: false,
            });
        }
        let number = index + 1;
        match &step.operation {
            Operation::Act(script) => {
                if let Err(err) = app.act(script) {
                    let (reason, alive) = classify_error(app, err, cancel);
                    return Err(StepFailure {
                        message: format!("step {number} ({}): {reason}", step.name),
                        snapshot: None,
                        alive,
                    });
                }
            }
            Operation::Expect(expect) => {
                let ui = take_snapshot(app, cancel).map_err(|(reason, alive)| StepFailure {
                    message: format!("step {number} ({}): {reason}", step.name),
                    snapshot: None,
                    alive,
                })?;
                if let Err(err) = assertions::check(&ui, expect) {
                    return Err(StepFailure {
                        message: format!("step {number} ({}): {err}", step.name),
                        snapshot: Some(ui),
                        alive: true,
                    });
                }
            }
            // Diagnose never compares or updates screenshot baselines.
            Operation::Screenshot(_) => {}
        }
    }
    Ok(())
}

fn take_snapshot(app: &mut Session<'_>, cancel: &AtomicBool) -> Result<Value, (String, bool)> {
    app.snapshot()
        .map_err(|err| classify_error(app, err, cancel))
}

/// Only wait on `app.exited()` when the control socket itself broke. Ordinary
/// protocol errors (`NO_MATCH`, `NOT_IN_VIEW`, timeouts) leave the app alive.
fn classify_error(app: &mut Session<'_>, error: String, cancel: &AtomicBool) -> (String, bool) {
    if cancel.load(Ordering::Relaxed) {
        return ("diagnosis cancelled".into(), false);
    }
    let broken_transport = app.fault() == Some(Fault::Lost);
    if broken_transport && let Some(status) = app.exited() {
        return (format!("app exited ({status})"), false);
    }
    (error, !broken_transport)
}

/// A follow-up inspect can see a later frame. Keep the snapshot authoritative
/// and only attach a location when the control still matches. Bound round trips
/// even for a screen with hundreds of findings.
fn add_sources(app: &mut Session<'_>, issues: &mut [Value], cancel: &AtomicBool) {
    if !app.supports("inspect") {
        return;
    }
    let mut seen = std::collections::HashMap::<String, Value>::new();
    for issue in issues {
        let Some(id) = issue["id"].as_str() else {
            continue;
        };
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        if issue["code"] == "duplicate_automation_id"
            || tui_lipan::AutomationId::try_new(id).is_err()
        {
            continue;
        }
        let answer = if let Some(answer) = seen.get(id) {
            answer
        } else {
            if seen.len() >= 16 {
                continue;
            }
            let Ok(reply) = app.query(&format!("inspect #{id}")) else {
                break;
            };
            seen.entry(id.to_owned()).or_insert(reply)
        };
        if answer["automation_id"] == id
            && answer["bounds"] == issue["bounds"]
            && answer["source"].is_object()
        {
            issue["source"] = answer["source"].clone();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancellation_stops_immediately_without_spawning() {
        let cancel = AtomicBool::new(true);
        let viewports = vec!["40x24".into(), "80x24".into()];
        let outcome = run_viewports(
            Path::new("/nonexistent-lipan-binary"),
            &[],
            &viewports,
            &[],
            false,
            false,
            true,
            &cancel,
        )
        .unwrap();
        assert!(outcome.cancelled);
        assert!(outcome.runs.is_empty());
    }

    #[test]
    fn start_error_records_failure_and_continues_remaining_viewports() {
        let cancel = AtomicBool::new(false);
        let viewports = vec!["40x24".into(), "60x24".into()];
        let outcome = run_viewports(
            Path::new("/bin/sh"),
            &["-c".into(), "exit 7".into()],
            &viewports,
            &[],
            false,
            false,
            true,
            &cancel,
        )
        .unwrap();
        assert!(!outcome.cancelled);
        assert_eq!(outcome.runs.len(), 2);
        for (run, expected_vp) in outcome.runs.iter().zip(["40x24", "60x24"]) {
            assert_eq!(run.viewport, expected_vp);
            assert!(run.issues.is_empty());
            let err = run.error.as_deref().unwrap_or("");
            assert!(err.contains("exited before hello"), "{err}");
        }
    }
}
