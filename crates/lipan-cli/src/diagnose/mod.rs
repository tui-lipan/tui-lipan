//! `lipan diagnose` runs a trusted app headlessly on Unix across one viewport or
//! a responsive width sweep, optionally after replaying a scenario, and reports
//! semantic layout and UI issues.
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) mod accessibility;
#[cfg_attr(not(unix), allow(dead_code))]
mod options;
#[cfg_attr(not(unix), allow(dead_code))]
mod report;
#[cfg_attr(not(unix), allow(dead_code))]
mod rules;
#[cfg(unix)]
mod runner;
#[cfg_attr(not(unix), allow(dead_code))]
mod sweep;

use std::ffi::OsString;
use std::io::{self, Write};
use std::process::ExitCode;

const HELP: &str = "lipan diagnose [options] [cargo build options] [-- app args]

Run a trusted app headlessly on Unix across one viewport or a responsive width
sweep, optionally replaying a scenario first, and report layout and UI issues.
Compiles once and starts a fresh isolated process for each viewport.

  --viewport WxH            Diagnose one terminal size (default scenario or 80x24)
  --sweep A..B[:STEP]xH     Sweep widths A through B inclusive at height H
                            (step defaults to 1; at most 64 viewports)
  --scenario PATH           Replay act and expect steps before diagnosing each
                            viewport (does not override --viewport or --sweep;
                            resize actions are rejected and screenshots skipped)
  --strict                  Fail on warnings in addition to errors
  --accessibility           Also run opt-in accessibility and semantic consistency checks
  --json                    Print a single JSON report to stdout, including errors

  lipan diagnose --example todo
  lipan diagnose --example todo --viewport 60x24
  lipan diagnose --example todo --accessibility
  lipan diagnose --example todo --sweep 40..120:10x24
  lipan diagnose --example todo --scenario crates/lipan-cli/scenarios/todo.yaml --sweep 40..120:10x24
  lipan diagnose --example todo --sweep 40..120:10x24 --strict --json

Exits 0 when all viewports pass, 1 on errors (or warnings with --strict), and
130 if interrupted. Enables tui-lipan/ui-snapshot-json. For a renamed
dependency pass --features alias/ui-snapshot-json.";

pub(super) fn run(args: &[OsString]) -> ExitCode {
    let flags = args.iter().take_while(|arg| *arg != "--");
    if flags.clone().any(|arg| arg == "--help" || arg == "-h") {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    }
    let json = flags.clone().any(|arg| arg == "--json");
    let strict = flags.into_iter().any(|arg| arg == "--strict");

    #[cfg(not(unix))]
    {
        return emit_top_error("diagnose requires Unix control sockets", json, strict);
    }

    #[cfg(unix)]
    execute(args, json, strict)
}

#[cfg(unix)]
fn execute(args: &[OsString], json: bool, strict: bool) -> ExitCode {
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    use options::Options;

    let options = match Options::parse(args) {
        Ok(options) => options,
        Err(error) => return emit_top_error(&error, json, strict),
    };
    let scenario = match options
        .scenario
        .as_deref()
        .map(crate::verify::scenario::Scenario::read)
        .transpose()
    {
        Ok(scenario) => scenario,
        Err(error) => return emit_top_error(&error, options.json, options.strict),
    };
    let viewports = options.resolve_viewports(scenario.as_ref());
    let steps = scenario.as_ref().map_or(&[][..], |s| s.steps.as_slice());
    for (index, step) in steps.iter().enumerate() {
        if let crate::verify::scenario::Operation::Act(script) = &step.operation
            && crate::verify::selector::actions(script).any(|(verb, _)| verb == "resize")
        {
            return emit_top_error(
                &format!(
                    "step {} resizes the screen. Remove the resize to diagnose fixed sizes or use lipan verify to replay it.",
                    index + 1
                ),
                options.json,
                options.strict,
            );
        }
    }

    let stopping = Arc::new(AtomicBool::new(false));
    {
        use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
        for signal in [SIGINT, SIGHUP, SIGTERM] {
            if let Err(error) = signal_hook::flag::register(signal, stopping.clone()) {
                return emit_top_error(&error.to_string(), options.json, options.strict);
            }
        }
    }

    let executable = match crate::dev::cancellable_build(&options.cargo, &stopping) {
        Ok(executable) => executable,
        Err(_) if stopping.load(std::sync::atomic::Ordering::Relaxed) => {
            let _ = emit_top_error("diagnosis cancelled", options.json, options.strict);
            return ExitCode::from(130);
        }
        Err(error) => return emit_top_error(&error.to_string(), options.json, options.strict),
    };
    let outcome = match runner::run_viewports(
        &executable,
        &options.app,
        &viewports,
        steps,
        options.strict,
        options.accessibility,
        options.json,
        &stopping,
    ) {
        Ok(outcome) => outcome,
        Err(error) => return handle_io_error(error),
    };

    let top_error = outcome.cancelled.then_some("diagnosis cancelled");
    let report = report::build_report(&outcome.runs, options.strict, top_error);
    let write_result = if options.json {
        write_stdout_line(&report.to_string())
    } else {
        let summary = report::render_summary(&report);
        if summary.is_empty() {
            Ok(())
        } else {
            write_stdout(&summary)
        }
    };
    if let Err(error) = write_result {
        return handle_io_error(error);
    }

    if outcome.cancelled {
        ExitCode::from(130)
    } else if report["ok"] == true {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn emit_top_error(message: &str, json: bool, strict: bool) -> ExitCode {
    if json {
        let report = report::build_report(&[], strict, Some(message));
        if let Err(error) = write_stdout_line(&report.to_string()) {
            return handle_io_error(error);
        }
    } else {
        eprintln!("lipan: {message}");
    }
    ExitCode::FAILURE
}

#[cfg(unix)]
fn write_stdout(text: &str) -> io::Result<()> {
    let mut out = io::stdout().lock();
    out.write_all(text.as_bytes())?;
    out.flush()
}

fn write_stdout_line(line: &str) -> io::Result<()> {
    let mut out = io::stdout().lock();
    writeln!(out, "{line}")?;
    out.flush()
}

fn handle_io_error(error: io::Error) -> ExitCode {
    if error.kind() != io::ErrorKind::BrokenPipe {
        eprintln!("lipan: cannot write output: {error}");
    }
    ExitCode::FAILURE
}
