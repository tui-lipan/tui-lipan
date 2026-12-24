//! Native recording and headless verification share one scenario format.
#[cfg(unix)]
mod assertions;
#[cfg_attr(not(unix), allow(dead_code))]
mod scenario;
#[cfg(unix)]
mod session;

#[cfg(unix)]
use scenario::Scenario;
#[cfg(unix)]
use serde_json::Value;
use serde_json::json;
use std::ffi::OsString;
use std::io::{self, IsTerminal};
use std::path::PathBuf;
use std::process::{Command, ExitCode};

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

Enables tui-lipan/ui-snapshot-json. For a renamed dependency, pass
--features alias/ui-snapshot-json.";

struct Options {
    file: PathBuf,
    cargo: Vec<OsString>,
    app: Vec<OsString>,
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
            if arg == flag {
                let path = args
                    .next()
                    .filter(|v| !v.is_empty() && !v.as_encoded_bytes().starts_with(b"-"))
                    .ok_or_else(|| format!("{flag} requires a path"))?;
                if file.replace(PathBuf::from(path)).is_some() {
                    return Err(format!("use {flag} only once"));
                }
            } else {
                cargo.push(arg.clone());
            }
        }
        let file = file.ok_or_else(|| format!("missing {flag} PATH"))?;
        if !cargo.iter().any(|arg| {
            arg.to_string_lossy()
                .split([',', ' '])
                .any(|f| f.ends_with("/ui-snapshot-json"))
        }) {
            cargo.extend(["--features".into(), "tui-lipan/ui-snapshot-json".into()]);
        }
        Ok(Self {
            file,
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
fn verify(options: Options, json: bool) -> Result<bool, String> {
    let scenario = Scenario::read(&options.file)?;
    let exe = options.build()?;
    let mut runs = Vec::new();
    let mut success = true;
    for viewport in &scenario.viewports {
        let mut steps = Vec::new();
        let started = std::time::Instant::now();
        if !json {
            println!("\n  {viewport}  {}", options.file.display());
        }
        let mut report = |name: &str, result: Result<(), String>| {
            let number = steps.len() + 1;
            if !json {
                match &result {
                    Ok(()) => println!("  ✓ {name}"),
                    Err(error) => println!("  ✗ {name}  ·  step {number}\n    {error}"),
                }
            }
            steps.push(json!({"step":number,"name":name,"ok":result.is_ok(),"error":result.as_ref().err()}));
            result
        };
        let result = session::Session::start(&exe, &options.app, viewport).and_then(|mut app| {
            for step in &scenario.steps {
                let outcome = match &step.operation {
                    scenario::Operation::Act(script) => app.act(script),
                    scenario::Operation::Expect(expect) => {
                        app.snapshot().and_then(|ui| assertions::check(&ui, expect))
                    }
                };
                report(&step.name, outcome)?;
            }
            app.finish()
        });
        let ms = started.elapsed().as_millis();
        if !json {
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
    if json {
        println!("{}", json!({"version":1,"ok":success,"runs":runs}));
    }
    Ok(success)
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
