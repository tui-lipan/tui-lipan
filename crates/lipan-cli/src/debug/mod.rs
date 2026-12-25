//! `lipan debug` reads commands, one per line, and answers each with text or one
//! JSON object. It only ever controls the private app that it started.
#[cfg(unix)]
mod session;
#[cfg(unix)]
mod tree;
#[cfg(unix)]
mod view;

use std::ffi::OsString;
use std::process::ExitCode;

const HELP: &str = "lipan debug [options] [cargo build options] [-- app args]

Run a trusted app headlessly on Unix, step through a scenario or send actions,
and inspect focus, layout, values and what each step changed. Type help inside
for the commands, or write one command per line to stdin.

  --scenario PATH     Load a YAML or JSON scenario without running it
  --viewport WxH      Terminal size (default the first in the scenario, or 80x24)
  --baseline-dir DIR  Read PNGs for screenshot steps here (default PATH.baselines)
  --json              Answer each command with one JSON object per line

  lipan debug --example todo
  lipan debug --example todo --scenario crates/lipan-cli/scenarios/todo.yaml
  printf 'continue\\ntree\\n' | lipan debug --scenario repro.json --json

The app starts with a fresh private home and working directory. Only save,
snapshot and png write outside it, each to a new private file that you name.
Without a terminal on stdin, a failed command sets a nonzero exit status.

Enables tui-lipan/ui-snapshot-json. Add --features tui-lipan/devtools for trace
and for what covers or clips a widget, or tui-lipan/ui-snapshot-png for png.
For a renamed dependency pass --features alias/ui-snapshot-json.";

pub(super) fn run(args: &[OsString]) -> ExitCode {
    let mut flags = args.iter().take_while(|arg| *arg != "--");
    if flags.any(|arg| arg == "--help" || arg == "-h") {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    }
    #[cfg(unix)]
    return repl::run(args);
    #[cfg(not(unix))]
    {
        eprintln!("lipan: debug requires Unix control sockets");
        ExitCode::FAILURE
    }
}

#[cfg(unix)]
mod repl {
    use std::ffi::OsString;
    use std::fs::Permissions;
    use std::io::{self, BufRead, IsTerminal, Read, Write};
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    use std::process::ExitCode;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::{Receiver, RecvTimeoutError, sync_channel};
    use std::time::Duration;

    use serde_json::{Value, json};

    use super::session::{Debugger, Setup};
    use super::view;
    use crate::verify::scenario::{Scenario, check_size};
    use crate::verify::{enable_semantic_json, visual};

    /// A control request has the same limit.
    const MAX_LINE: u64 = 64 * 1024;

    #[derive(Default)]
    struct Options {
        scenario: Option<PathBuf>,
        viewport: Option<String>,
        baseline_dir: Option<PathBuf>,
        json: bool,
        cargo: Vec<OsString>,
        app: Vec<OsString>,
    }

    impl Options {
        fn parse(args: &[OsString]) -> Result<Self, String> {
            let mut options = Self::default();
            let mut args = args.iter();
            while let Some(arg) = args.next() {
                let Some(flag) = arg
                    .to_str()
                    .filter(|arg| matches!(*arg, "--scenario" | "--viewport" | "--baseline-dir"))
                else {
                    match arg.to_str() {
                        Some("--") => break,
                        Some("--json") => options.json = true,
                        _ => options.cargo.push(arg.clone()),
                    }
                    continue;
                };
                let value = args
                    .next()
                    .filter(|v| !v.is_empty() && !v.as_encoded_bytes().starts_with(b"-"))
                    .ok_or_else(|| format!("{flag} requires a value"))?;
                let repeated = match flag {
                    "--scenario" => options.scenario.replace(value.into()).is_some(),
                    "--baseline-dir" => options.baseline_dir.replace(value.into()).is_some(),
                    _ => {
                        let size = value.to_str().ok_or("expected WIDTHxHEIGHT")?;
                        check_size(size)?;
                        options.viewport.replace(size.into()).is_some()
                    }
                };
                if repeated {
                    return Err(format!("use {flag} only once"));
                }
            }
            options.app = args.cloned().collect();
            enable_semantic_json(&mut options.cargo);
            Ok(options)
        }

        fn prepare(mut self) -> Result<Setup, String> {
            let scenario = self.scenario.as_deref().map(Scenario::read).transpose()?;
            let screenshots = scenario.as_ref().is_some_and(Scenario::has_screenshots);
            if screenshots {
                visual::enable_png(&mut self.cargo);
            } else if self.baseline_dir.is_some() {
                return Err("--baseline-dir requires a scenario with a screenshot step".into());
            }
            let (viewports, steps) = scenario.map_or_else(
                || (vec!["80x24".into()], Vec::new()),
                |scenario| (scenario.viewports, scenario.steps),
            );
            let images = tempfile::Builder::new()
                .prefix("lipan-debug-")
                .permissions(Permissions::from_mode(0o700))
                .tempdir()
                .map_err(|e| e.to_string())?;
            Ok(Setup {
                executable: crate::dev::initial_build(&self.cargo).map_err(|e| e.to_string())?,
                args: self.app,
                viewport: self.viewport.unwrap_or_else(|| viewports[0].clone()),
                scenario: steps,
                baselines: self.scenario.map(|file| {
                    visual::Baselines::new(&file, self.baseline_dir, false).keep_in(images.path())
                }),
                _images: images,
            })
        }
    }

    enum End {
        /// A final `quit` or the end of input. Holds whether a command failed.
        Done(bool),
        Interrupted,
    }

    pub(super) fn run(args: &[OsString]) -> ExitCode {
        let json = args
            .iter()
            .take_while(|arg| *arg != "--")
            .any(|arg| arg == "--json");
        let stopping = Arc::new(AtomicBool::new(false));
        let result = Options::parse(args)
            .and_then(Options::prepare)
            .and_then(|setup| {
                use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
                for signal in [SIGINT, SIGHUP, SIGTERM] {
                    signal_hook::flag::register(signal, stopping.clone())
                        .map_err(|e| e.to_string())?;
                }
                Debugger::start(setup, &stopping)
            });
        let debugger = match result {
            Ok(debugger) => debugger,
            Err(error) => {
                if json {
                    let failure = json!({"version":1,"command":"start","ok":false,"error":error});
                    let _ = writeln!(io::stdout(), "{failure}");
                } else {
                    eprintln!("lipan: {error}");
                }
                return ExitCode::FAILURE;
            }
        };
        let interactive = io::stdin().is_terminal();
        match converse(debugger, json, interactive, &stopping) {
            Ok(End::Done(failed)) if failed && !interactive => ExitCode::FAILURE,
            Ok(End::Done(_)) => ExitCode::SUCCESS,
            Ok(End::Interrupted) => ExitCode::from(130),
            Err(error) => {
                // A closed pipe, as in `lipan debug | head`, needs no message.
                if error.kind() != io::ErrorKind::BrokenPipe {
                    eprintln!("lipan: cannot write output: {error}");
                }
                ExitCode::FAILURE
            }
        }
    }

    fn converse(
        mut debugger: Debugger<'_>,
        json: bool,
        interactive: bool,
        stopping: &AtomicBool,
    ) -> io::Result<End> {
        let reply = |command: &str, result: Result<Value, String>| -> io::Result<bool> {
            let mut reply = json!({"command": command, "ok": result.is_ok()});
            match result {
                Ok(Value::Object(fields)) => {
                    for (key, value) in fields {
                        reply[key.as_str()] = value;
                    }
                }
                Ok(_) => {}
                Err(error) => reply["error"] = error.into(),
            }
            if command == "start" {
                reply["version"] = 1.into();
            }
            let mut out = io::stdout().lock();
            if json {
                writeln!(out, "{reply}")?;
            } else {
                out.write_all(view::render(&reply).as_bytes())?;
            }
            out.flush()?;
            Ok(reply["ok"] == true)
        };

        reply("start", Ok(debugger.describe()))?;
        let prompt = interactive && !json && io::stdout().is_terminal();
        if prompt {
            println!("  Type help for commands. Ctrl+D quits.");
        }
        let lines = read_lines();
        let mut failed = false;
        loop {
            if prompt {
                let mut out = io::stdout().lock();
                out.write_all(b"lipan> ")?;
                out.flush()?;
            }
            let line = loop {
                if stopping.load(Ordering::Relaxed) {
                    return Ok(End::Interrupted);
                }
                match lines.recv_timeout(Duration::from_millis(50)) {
                    Ok(line) => break Some(line),
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break None,
                }
            };
            let Some(line) = line else {
                if prompt {
                    println!();
                }
                break;
            };
            let (command, result) = match line {
                Err(error) => ("input".to_owned(), Err(error)),
                Ok(line) => {
                    let line = line.trim();
                    let (verb, arg) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
                    match verb {
                        "" => continue,
                        "quit" | "exit" if arg.is_empty() => break,
                        _ => (verb.to_owned(), debugger.command(verb, arg.trim())),
                    }
                }
            };
            // Ctrl+C reaches the app too. Its exit is not a finding.
            if stopping.load(Ordering::Relaxed) {
                return Ok(End::Interrupted);
            }
            failed |= !reply(&command, result)?;
        }
        failed |= !reply("quit", debugger.finish().map(|()| json!({})))?;
        Ok(End::Done(failed))
    }

    /// Read ahead by at most one line, on a thread that a signal need not wake.
    fn read_lines() -> Receiver<Result<String, String>> {
        let (sender, receiver) = sync_channel(1);
        std::thread::spawn(move || {
            let mut input = io::stdin().lock();
            loop {
                let mut line = Vec::new();
                let read = input.by_ref().take(MAX_LINE).read_until(b'\n', &mut line);
                let line = match read {
                    Ok(0) => return,
                    Ok(_) if line.len() as u64 == MAX_LINE && !line.ends_with(b"\n") => {
                        let _ = input.skip_until(b'\n');
                        Err("a command is limited to 64 KiB".into())
                    }
                    Ok(_) => String::from_utf8(line).map_err(|_| "expected UTF-8 input".into()),
                    Err(error) => {
                        let _ = sender.send(Err(format!("cannot read input: {error}")));
                        return;
                    }
                };
                if sender.send(line).is_err() {
                    return;
                }
            }
        });
        receiver
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn debug_options_stay_apart_from_cargo_and_app_arguments() {
            let parse = |args: &[&str]| {
                Options::parse(&args.iter().map(OsString::from).collect::<Vec<_>>())
            };
            let options = parse(&[
                "--example",
                "todo",
                "--viewport",
                "100x30",
                "--json",
                "--",
                "--viewport",
                "x",
            ])
            .unwrap();
            assert_eq!(options.viewport.as_deref(), Some("100x30"));
            assert_eq!(options.app, ["--viewport", "x"]);
            assert_eq!(options.cargo[..2], ["--example", "todo"]);
            assert!(options.json);
            for bad in [
                &["--viewport", "0x9"][..],
                &["--viewport"],
                &["--scenario", "--json"],
                &["--scenario", "a", "--scenario", "b"],
            ] {
                assert!(parse(bad).is_err(), "{bad:?}");
            }
        }
    }
}
