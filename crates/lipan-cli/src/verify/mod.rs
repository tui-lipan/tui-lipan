//! Native recording and headless verification share one scenario format.
#[cfg(unix)]
pub(crate) mod assertions;
#[cfg(unix)]
pub(crate) mod failure;
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) mod scenario;
#[cfg(unix)]
pub(crate) mod selector;
#[cfg(unix)]
pub(crate) mod session;
#[cfg(unix)]
pub(crate) mod visual;

#[cfg(unix)]
use scenario::Scenario;
#[cfg(unix)]
use serde_json::Value;
use serde_json::json;
use std::ffi::OsString;
use std::io::{self, IsTerminal};
use std::path::PathBuf;
#[cfg(unix)]
use std::process::Stdio;
use std::process::{Command, ExitCode};
#[cfg(unix)]
use std::sync::atomic::{AtomicBool, Ordering};

const HELP: &str = "lipan record --output NEW.json [cargo build options] [-- app args]
lipan verify --scenario PATH [--accessibility] [--json] [cargo build options] [-- app args]
lipan replay --scenario PATH [--accessibility] [--json] [cargo build options] [-- app args]

Record ordinary input in a trusted fullscreen app. Use synthetic data and quit
normally to save. Review the file before sharing. Add expect steps to check UI
state. Verify and replay run the same YAML or JSON scenario on Unix, in a
fresh private working directory per viewport. Use absolute paths for fixtures.

  lipan record --example todo --output actions.json
  lipan replay --example todo --scenario actions.json
  lipan verify --example todo --scenario crates/lipan-cli/scenarios/todo.yaml --json
  lipan verify --example todo --scenario crates/lipan-cli/scenarios/todo.yaml --accessibility

  --accessibility     Run the opt-in accessibility audit after each viewport passes
Add a screenshot step (e.g. - screenshot: draft) to compare bitmap PNGs.
  --baseline-dir DIR  Read PNGs here (default PATH.baselines)
  --update-baselines  Accept screenshots after all viewports pass
Screenshots may contain secrets. Review changes before committing.

Enables tui-lipan/ui-snapshot-json and, for screenshots, ui-snapshot-png.
For a renamed dependency pass --features alias/ui-snapshot-json.";

struct Options {
    file: PathBuf,
    #[cfg(unix)]
    baseline_dir: Option<PathBuf>,
    #[cfg(unix)]
    update_baselines: bool,
    #[cfg_attr(not(unix), allow(dead_code))]
    accessibility: bool,
    cargo: Vec<OsString>,
    app: Vec<OsString>,
}

pub(crate) fn enable_semantic_json(cargo: &mut Vec<OsString>) {
    if !cargo.iter().any(|arg| {
        arg.to_string_lossy()
            .split([',', ' ', '='])
            .any(|f| f.ends_with("/ui-snapshot-json"))
    }) {
        cargo.extend(["--features".into(), "tui-lipan/ui-snapshot-json".into()]);
    }
}

impl Options {
    fn parse(record: bool, args: &[OsString]) -> Result<Self, String> {
        let (flag, other) = if record {
            ("--output", "--scenario")
        } else {
            ("--scenario", "--output")
        };
        let mut cargo = Vec::new();
        let mut file = None;
        let mut baseline_dir = None;
        let mut update_baselines = false;
        let mut accessibility = false;
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            if arg == "--" {
                break;
            }
            if arg == "--json" && !record {
                continue;
            }
            if arg == "--accessibility" && !record {
                accessibility = true;
                continue;
            }
            if arg == "--json" || arg == "--accessibility" || arg == other {
                return Err(format!("invalid option for this command. Use {flag} PATH"));
            }
            if !record && arg == "--update-baselines" {
                if update_baselines {
                    return Err("use --update-baselines only once".into());
                }
                update_baselines = true;
            } else if arg == flag || (!record && arg == "--baseline-dir") {
                let (flag, dest) = if arg == flag {
                    (flag, &mut file)
                } else {
                    ("--baseline-dir", &mut baseline_dir)
                };
                let path = args
                    .next()
                    .filter(|v| !v.is_empty() && !v.as_encoded_bytes().starts_with(b"-"))
                    .ok_or_else(|| format!("{flag} requires a path"))?;
                if dest.replace(PathBuf::from(path)).is_some() {
                    return Err(format!("use {flag} only once"));
                }
            } else {
                cargo.push(arg.clone());
            }
        }
        let file = file.ok_or_else(|| format!("missing {flag} PATH"))?;
        enable_semantic_json(&mut cargo);
        Ok(Self {
            file,
            #[cfg(unix)]
            baseline_dir,
            #[cfg(unix)]
            update_baselines,
            accessibility,
            cargo,
            app: args.cloned().collect(),
        })
    }

    fn build(&self) -> Result<PathBuf, String> {
        crate::dev::initial_build(&self.cargo).map_err(|e| e.to_string())
    }

    fn record(&self) -> Result<(), String> {
        if self.file.try_exists().map_err(|e| e.to_string())? {
            return Err("recording destination already exists. Choose a new file".into());
        }
        if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
            return Err("record needs an interactive terminal".into());
        }
        let exe = self.build()?;
        eprintln!(
            "  Recording input to {} · use synthetic data · quit to save",
            self.file.display()
        );
        let status = Command::new(exe)
            .args(&self.app)
            .env_remove("TUI_LIPAN_DEBUG")
            .env_remove("TUI_LIPAN_DEBUG_FILE")
            .env_remove("TUI_LIPAN_CONTROL")
            .env_remove("TUI_LIPAN_AUTOMATION_HEADLESS")
            .env_remove("TUI_LIPAN_SNAPSHOT")
            .env_remove("TUI_LIPAN_RECORD")
            .env_remove("TUI_LIPAN_DEV_RELOAD_V1")
            .env(
                "TUI_LIPAN_RECORD_INPUT",
                std::path::absolute(&self.file).map_err(|e| e.to_string())?,
            )
            .status()
            .map_err(|e| e.to_string())?;
        if !status.success() {
            return Err(format!("app exited with {status}"));
        }
        if !self.file.is_file() {
            return Err(
                "no recording produced. Check that the app supports native input recording".into(),
            );
        }
        let (steps, redacted) = scenario::recording_summary(&self.file)?;
        eprintln!("  ✓ Saved {steps} steps to {}", self.file.display());
        if redacted > 0 {
            eprintln!("    Replace {redacted} redacted steps before replay.");
        } else if steps == 0 {
            eprintln!("    Empty recording. Interact with the app before quitting to replay it.");
        }
        Ok(())
    }
}

pub(super) fn run(record: bool, args: &[OsString]) -> ExitCode {
    let flags = args.iter().take_while(|a| *a != "--");
    if flags.clone().any(|arg| arg == "--help" || arg == "-h") {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    }
    let json = !record && flags.into_iter().any(|a| a == "--json");
    let result = Options::parse(record, args).and_then(|options| {
        if record {
            options.record().map(|()| true)
        } else {
            verify(options, json)
        }
    });
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(message) => {
            if json {
                println!(
                    "{}",
                    json!({"version":1,"ok":false,"error":message,"runs":[]})
                );
            } else {
                eprintln!("lipan: {message}");
            }
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(unix))]
fn verify(_: Options, _: bool) -> Result<bool, String> {
    Err("verify and replay require Unix control sockets".into())
}

#[cfg(unix)]
fn verify(mut options: Options, json: bool) -> Result<bool, String> {
    let scenario = Scenario::read(&options.file)?;
    if scenario.has_screenshots() {
        visual::enable_png(&mut options.cargo);
    } else if options.baseline_dir.is_some() || options.update_baselines {
        return Err("baseline options require a screenshot step".into());
    }
    let exe = options.build()?;
    let baselines = visual::Baselines::new(
        &options.file,
        options.baseline_dir,
        options.update_baselines,
    );
    let launch = Launch {
        exe: &exe,
        args: &options.app,
        cargo: &options.cargo,
        file: &options.file,
    };
    let report = run_scenario_with_accessibility(
        &launch,
        &scenario,
        &baselines,
        json,
        options.accessibility,
        &AtomicBool::new(false),
    );
    if json {
        println!("{report}");
    }
    Ok(report["ok"] == true)
}

/// What to run, and the options that a failure report repeats.
#[cfg(unix)]
pub(crate) struct Launch<'a> {
    pub exe: &'a std::path::Path,
    pub args: &'a [OsString],
    pub cargo: &'a [OsString],
    pub file: &'a std::path::Path,
}

#[cfg(unix)]
pub(crate) fn run_scenario(
    launch: &Launch,
    scenario: &Scenario,
    baselines: &visual::Baselines,
    quiet: bool,
    cancel: &AtomicBool,
) -> Value {
    run_scenario_with_accessibility(launch, scenario, baselines, quiet, false, cancel)
}

#[cfg(unix)]
fn run_scenario_with_accessibility(
    launch: &Launch,
    scenario: &Scenario,
    baselines: &visual::Baselines,
    quiet: bool,
    accessibility: bool,
    cancel: &AtomicBool,
) -> Value {
    let mut updates = Vec::new();
    let mut runs = Vec::new();
    let mut success = true;
    for viewport in &scenario.viewports {
        if cancel.load(Ordering::Relaxed) {
            success = false;
            break;
        }
        let mut steps = Vec::new();
        let started = std::time::Instant::now();
        if !quiet {
            println!("\n  {viewport}  {}", launch.file.display());
        }
        let mut report = |name: &str, result: Result<(), String>, visual: Option<Value>| {
            let number = steps.len() + 1;
            if !quiet {
                match &result {
                    Ok(()) => println!("  ✓ {name}"),
                    Err(error) => println!("  ✗ {name}  ·  step {number}\n    {error}"),
                }
            }
            let mut entry = json!({"step":number,"name":name,"ok":result.is_ok(),"error":result.as_ref().err()});
            if let Some(visual) = visual {
                entry["visual"] = visual;
            }
            steps.push(entry);
            result
        };
        // A cancelled run has nothing to explain. Its report is discarded.
        let mut failure = None;
        let mut accessibility_issues: Option<Vec<Value>> = None;
        let result =
            session::Session::start(launch.exe, launch.args, viewport, cancel, Stdio::null())
                .inspect_err(|error| failure = Some(failure::outside_steps("startup", error)))
                .and_then(|mut app| {
                    for (index, step) in scenario.steps.iter().enumerate() {
                        if cancel.load(Ordering::Relaxed) {
                            return Err("verification cancelled".into());
                        }
                        let mut visual = None;
                        let mut seen = None;
                        let mut outcome = match &step.operation {
                            scenario::Operation::Act(script) => app.act(script),
                            scenario::Operation::Expect(expect) => app
                                .snapshot()
                                .and_then(|ui| assertions::check(seen.insert(ui), expect)),
                            scenario::Operation::Screenshot(id) => {
                                let (result, details) =
                                    baselines.check(&mut app, id, viewport, &mut updates);
                                visual = Some(details);
                                result
                            }
                        };
                        if let Err(error) = outcome {
                            if cancel.load(Ordering::Relaxed) {
                                return Err("verification cancelled".into());
                            }
                            let (error, details) = failure::at_step(
                                &mut app,
                                index + 1,
                                step,
                                error,
                                seen,
                                visual.as_ref(),
                            );
                            failure = Some(details);
                            outcome = Err(error);
                        }
                        report(&step.name, outcome, visual)?;
                    }
                    if accessibility {
                        if cancel.load(Ordering::Relaxed) {
                            return Err("verification cancelled".into());
                        }
                        let audit_result = match app.snapshot() {
                            Ok(ui) => {
                                let (outcome, issues) = evaluate_accessibility_audit(&ui);
                                accessibility_issues = Some(issues);
                                outcome
                            }
                            Err(_)
                                if app.fault()
                                    == Some(session::Fault::Refused("DUPLICATE_AUTOMATION_ID")) =>
                            {
                                accessibility_issues = Some(vec![json!({
                                    "code": "duplicate_automation_id",
                                    "severity": "error",
                                    "id": app.duplicate_id(),
                                    "role": "application",
                                    "message": "The app cannot capture this screen because controls share an automation ID. Give each a unique ID.",
                                    "bounds": null,
                                    "clipped_bounds": null,
                                })]);
                                Err("duplicate automation ID prevented semantic capture".into())
                            }
                            Err(err) => Err(err),
                        };
                        let step_result = report("accessibility audit", audit_result, None);
                        if !quiet
                            && let Some(issues) = accessibility_issues.as_deref()
                        {
                            let warnings = format_accessibility_warnings(issues);
                            if !warnings.is_empty() {
                                print!("{warnings}");
                            }
                        }
                        step_result?;
                    }
                    app.finish().inspect_err(|error| {
                        failure = Some(failure::outside_steps("shutdown", error))
                    })
                });
        let failure = failure
            .filter(|_| !cancel.load(Ordering::Relaxed))
            .map(|mut failure| {
                let kind = failure["kind"].as_str().unwrap_or_default();
                let dir = baselines.custom_dir().map(|dir| dir.as_os_str());
                let command = failure::reproduce(launch, dir, viewport, kind);
                failure["reproduce"] = command;
                failure["viewport"] = viewport.as_str().into();
                failure
            });
        let ms = started.elapsed().as_millis();
        if !quiet {
            match &result {
                Ok(()) => println!("  {} steps passed  ·  {ms} ms", steps.len()),
                Err(error) if steps.last().is_none_or(|step: &Value| step["ok"] == true) => {
                    println!("  ✗ {error}")
                }
                Err(_) => {}
            }
            if let Some(failure) = &failure {
                print!("{}", failure::text(failure));
            }
        }
        success &= result.is_ok();
        let mut run = json!({"viewport":viewport,"ok":result.is_ok(),"error":result.err(),"elapsed_ms":ms,"steps":steps});
        if let Some(issues) = accessibility_issues {
            run["accessibility_issues"] = issues.into();
        }
        if let Some(failure) = failure {
            run["failure"] = failure;
        }
        runs.push(run);
    }
    let mut report = json!({"version":1,"ok":success});
    if success
        && !updates.is_empty()
        && let Err(error) = visual::publish(updates, &mut runs, quiet)
    {
        report["ok"] = false.into();
        report["error"] = error.clone().into();
        if !quiet {
            eprintln!("lipan: {error}");
        }
    }
    report["runs"] = runs.into();
    report
}

#[cfg(unix)]
fn evaluate_accessibility_audit(ui: &Value) -> (Result<(), String>, Vec<Value>) {
    let issues = crate::diagnose::accessibility::analyze(ui);
    let error_count = issues.iter().filter(|f| f["severity"] == "error").count();
    let warning_count = issues.len().saturating_sub(error_count);
    let outcome = if error_count > 0 {
        let codes: Vec<_> = issues
            .iter()
            .filter(|f| f["severity"] == "error")
            .filter_map(|f| f["code"].as_str())
            .take(3)
            .collect();
        Err(format!(
            "{error_count} accessibility error(s), {warning_count} warning(s) ({})",
            codes.join(", ")
        ))
    } else {
        Ok(())
    };
    (outcome, issues)
}

#[cfg(unix)]
fn format_accessibility_warnings(issues: &[Value]) -> String {
    use std::fmt::Write;

    let mut out = String::new();
    for issue in issues
        .iter()
        .filter(|issue| issue["severity"].as_str() == Some("warning"))
    {
        let code = issue["code"].as_str().unwrap_or("unknown");
        let role = issue["role"].as_str().filter(|s| !s.is_empty());
        let id = issue["id"].as_str().filter(|s| !s.is_empty());
        let message = issue["message"].as_str().unwrap_or_default();

        let _ = write!(out, "    ! [warning] {code}");
        match (role, id) {
            (Some(role), Some(id)) => {
                let _ = write!(out, "  {role} #{id}");
            }
            (Some(role), None) => {
                let _ = write!(out, "  {role}");
            }
            (None, Some(id)) => {
                let _ = write!(out, "  #{id}");
            }
            (None, None) => {}
        }
        if !message.is_empty() {
            let _ = write!(out, "  ·  {message}");
        }
        out.push('\n');
    }
    out.replace(|c: char| c.is_control() && c != '\n', "\u{fffd}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separate_cargo_options_from_app_arguments() {
        let args = [
            "--scenario",
            "case.yaml",
            "--accessibility",
            "--json",
            "--example",
            "todo",
            "--",
            "--json",
            "--output",
            "new",
        ]
        .map(OsString::from);
        let options = Options::parse(false, &args).unwrap();
        assert!(options.accessibility);
        assert_eq!(options.app, ["--json", "--output", "new"]);
        assert_eq!(
            options.cargo,
            [
                "--example",
                "todo",
                "--features",
                "tui-lipan/ui-snapshot-json"
            ]
        );
        assert!(Options::parse(true, &args).is_err());
        assert!(
            Options::parse(
                true,
                &["--output", "out.json", "--accessibility"].map(OsString::from)
            )
            .is_err()
        );
    }

    #[cfg(unix)]
    #[test]
    fn warning_only_accessibility_audit_succeeds_and_formats_warning_lines() {
        let viewport = json!({"x": 0, "y": 0, "w": 80, "h": 24});
        let modal_btn = json!({
            "automation_id": "ok",
            "role": "button",
            "name": "OK",
            "description": null,
            "value": null,
            "range": null,
            "text": null,
            "live": "off",
            "focused": true,
            "enabled": true,
            "read_only": false,
            "invalid": false,
            "busy": false,
            "modal": false,
            "selected": null,
            "expanded": null,
            "checked": null,
            "level": null,
            "bounds": {"x": 20, "y": 10, "w": 8, "h": 1},
            "clipped_bounds": {"x": 20, "y": 10, "w": 8, "h": 1},
            "in_view": true,
            "covered": false,
            "actionable": true,
            "actions": ["click", "focus"],
            "overlay_order": 1,
            "truncated": [],
            "children": [],
        });
        let unnamed_dialog = json!({
            "automation_id": "confirm_modal",
            "role": "dialog",
            "name": null,
            "description": null,
            "value": null,
            "range": null,
            "text": null,
            "live": "off",
            "focused": false,
            "enabled": true,
            "read_only": false,
            "invalid": false,
            "busy": false,
            "modal": true,
            "selected": null,
            "expanded": null,
            "checked": null,
            "level": null,
            "bounds": {"x": 10, "y": 4, "w": 40, "h": 10},
            "clipped_bounds": {"x": 10, "y": 4, "w": 40, "h": 10},
            "in_view": true,
            "covered": false,
            "actionable": false,
            "actions": [],
            "overlay_order": 1,
            "truncated": [],
            "children": [modal_btn],
        });
        let snap = json!({
            "schema": "tui-lipan.semantic/2",
            "generation": 1,
            "viewport": viewport,
            "root": {
                "automation_id": null,
                "role": "application",
                "name": null,
                "description": null,
                "value": null,
                "range": null,
                "text": null,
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
                "bounds": {"x": 0, "y": 0, "w": 80, "h": 24},
                "clipped_bounds": {"x": 0, "y": 0, "w": 80, "h": 24},
                "in_view": true,
                "covered": false,
                "actionable": false,
                "actions": [],
                "overlay_order": null,
                "truncated": [],
                "children": [unnamed_dialog],
            },
        });

        let (outcome, issues) = evaluate_accessibility_audit(&snap);
        assert!(
            outcome.is_ok(),
            "warnings must preserve passing status: {outcome:?}"
        );
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0]["code"], "unnamed_dialog");
        assert_eq!(issues[0]["severity"], "warning");

        let rendered = format_accessibility_warnings(&issues);
        assert!(rendered.contains("[warning] unnamed_dialog"), "{rendered}");
        assert!(rendered.contains("dialog #confirm_modal"), "{rendered}");
        assert!(
            rendered.contains("Visible dialog has no accessible name"),
            "{rendered}"
        );
    }
}
