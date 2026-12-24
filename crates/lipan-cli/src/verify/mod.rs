//! Native recording and headless verification share one scenario format.
#[cfg(unix)]
pub(crate) mod assertions;
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) mod scenario;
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
lipan verify --scenario PATH [--json] [cargo build options] [-- app args]
lipan replay --scenario PATH [--json] [cargo build options] [-- app args]

Record ordinary input in a trusted fullscreen app. Use synthetic data and quit
normally to save. Review the file before sharing. Add expect steps to check UI
state. Verify and replay run the same YAML or JSON scenario on Unix, in a
fresh private working directory per viewport. Use absolute paths for fixtures.

  lipan record --example todo --output actions.json
  lipan replay --example todo --scenario actions.json
  lipan verify --example todo --scenario crates/lipan-cli/scenarios/todo.yaml --json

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
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            if arg == "--" {
                break;
            }
            if arg == "--json" && !record {
                continue;
            }
            if arg == "--json" || arg == other {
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
    let report = run_scenario(
        &exe,
        &options.app,
        &options.file,
        &scenario,
        &baselines,
        json,
        &AtomicBool::new(false),
    );
    if json {
        println!("{report}");
    }
    Ok(report["ok"] == true)
}

#[cfg(unix)]
pub(crate) fn run_scenario(
    exe: &std::path::Path,
    args: &[OsString],
    file: &std::path::Path,
    scenario: &Scenario,
    baselines: &visual::Baselines,
    quiet: bool,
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
            println!("\n  {viewport}  {}", file.display());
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
        let result = session::Session::start(exe, args, viewport, cancel, Stdio::null()).and_then(
            |mut app| {
                for step in &scenario.steps {
                    if cancel.load(Ordering::Relaxed) {
                        return Err("verification cancelled".into());
                    }
                    let mut visual = None;
                    let outcome = match &step.operation {
                        scenario::Operation::Act(script) => app.act(script),
                        scenario::Operation::Expect(expect) => {
                            app.snapshot().and_then(|ui| assertions::check(&ui, expect))
                        }
                        scenario::Operation::Screenshot(id) => {
                            let (result, details) =
                                baselines.check(&mut app, id, viewport, &mut updates);
                            visual = Some(details);
                            result
                        }
                    };
                    report(&step.name, outcome, visual)?;
                }
                app.finish()
            },
        );
        let ms = started.elapsed().as_millis();
        if !quiet {
            match &result {
                Ok(()) => println!("  {} steps passed  ·  {ms} ms", steps.len()),
                Err(error) if steps.last().is_none_or(|step: &Value| step["ok"] == true) => {
                    println!("  ✗ {error}")
                }
                Err(_) => {}
            }
        }
        success &= result.is_ok();
        runs.push(json!({"viewport":viewport,"ok":result.is_ok(),"error":result.err(),"elapsed_ms":ms,"steps":steps}));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separate_cargo_options_from_app_arguments() {
        let args = [
            "--scenario",
            "case.yaml",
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
    }
}
