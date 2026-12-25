//! Build without competing for the app's terminal, and stop if the app quits.
use std::io::{self, BufRead, BufReader, Read, Seek};
use std::process::{Command, Output, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

pub(super) fn run(
    command: &mut Command,
    cancel: Option<&mut dyn FnMut() -> io::Result<bool>>,
    progress: &mut dyn FnMut(&str),
) -> io::Result<Output> {
    command.stdin(Stdio::null());
    let Some(cancel) = cancel else {
        return run_foreground(command, progress);
    };
    // File-backed output cannot fill a pipe while the supervisor waits on both children.
    let mut stdout = tempfile::tempfile()?;
    let mut stderr = tempfile::tempfile()?;
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut cargo = command
        .stdout(stdout.try_clone()?)
        .stderr(stderr.try_clone()?)
        .spawn()?;
    let status = loop {
        if let Some(status) = cargo.try_wait()? {
            break status;
        }
        if cancel()? {
            // Cargo is still our unreaped child. Its private group includes rustc and build scripts.
            #[cfg(unix)]
            {
                use rustix::process::{Pid, Signal, kill_process_group};
                if let Some(pid) = Pid::from_raw(cargo.id() as i32) {
                    let _ = kill_process_group(pid, Signal::KILL);
                }
            }
            let _ = cargo.kill();
            cargo.wait()?;
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "build cancelled",
            ));
        }
        progress("Building with Cargo");
        std::thread::sleep(Duration::from_millis(10));
    };
    let mut out = Output {
        status,
        stdout: Vec::new(),
        stderr: Vec::new(),
    };
    stdout.rewind()?;
    stderr.rewind()?;
    stdout.read_to_end(&mut out.stdout)?;
    stderr.read_to_end(&mut out.stderr)?;
    Ok(out)
}

enum Activity {
    Cargo(String),
    Artifact { fresh: bool },
}

fn run_foreground(command: &mut Command, progress: &mut dyn FnMut(&str)) -> io::Result<Output> {
    if !std::io::IsTerminal::is_terminal(&io::stderr()) {
        return command.output();
    }
    let mut cargo = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let (Some(stdout), Some(stderr)) = (cargo.stdout.take(), cargo.stderr.take()) else {
        return Err(io::Error::other("missing cargo pipes"));
    };
    // Drain both streams independently. Preserve the bytes for diagnostics and
    // executable selection, even when the status line skips intermediate updates.
    let (tx, rx) = mpsc::channel();
    let out = spawn_drain(stdout, tx.clone(), parse_artifact);
    let err = spawn_drain(stderr, tx, |line| parse_stderr(line).map(Activity::Cargo));
    let mut active = "Preparing Cargo build".to_owned();
    let mut built = 0;
    let mut cached = 0;
    loop {
        match rx.recv_timeout(Duration::from_millis(80)) {
            Ok(Activity::Cargo(msg)) => active = msg,
            Ok(Activity::Artifact { fresh: false }) => built += 1,
            Ok(Activity::Artifact { fresh: true }) => cached += 1,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        if built > 0 {
            progress(&format!("{active} · {built} built"));
        } else if cached > 0 {
            progress(&format!("{active} · {cached} cached"));
        } else {
            progress(&active);
        }
    }
    let join = |h: thread::JoinHandle<io::Result<Vec<u8>>>| {
        h.join()
            .unwrap_or_else(|_| Err(io::Error::other("cargo reader panicked")))
    };
    let (stdout, stderr, status) = (join(out), join(err), cargo.wait()?);
    Ok(Output {
        status,
        stdout: stdout?,
        stderr: stderr?,
    })
}

fn spawn_drain(
    stream: impl Read + Send + 'static,
    tx: mpsc::Sender<Activity>,
    parse: fn(&[u8]) -> Option<Activity>,
) -> thread::JoinHandle<io::Result<Vec<u8>>> {
    thread::spawn(move || {
        let (mut reader, mut raw, mut line) = (BufReader::new(stream), Vec::new(), Vec::new());
        while reader.read_until(b'\n', &mut line)? > 0 {
            raw.extend_from_slice(&line);
            for part in line.split(|&b| b == b'\r').filter(|p| !p.is_empty()) {
                if let Some(ev) = parse(part) {
                    let _ = tx.send(ev);
                }
            }
            line.clear();
        }
        Ok(raw)
    })
}

fn parse_artifact(line: &[u8]) -> Option<Activity> {
    let text = std::str::from_utf8(line)
        .ok()
        .filter(|s| s.contains("\"compiler-artifact\""))?;
    let msg: serde_json::Value = serde_json::from_str(text).ok()?;
    (msg["reason"].as_str() == Some("compiler-artifact")).then(|| Activity::Artifact {
        fresh: msg["fresh"].as_bool() == Some(true),
    })
}

fn parse_stderr(line: &[u8]) -> Option<String> {
    let plain = tui_lipan::RichText::from_ansi(&String::from_utf8_lossy(line));
    let clean = plain.plain_content().replace(char::is_control, "");
    let text = clean.trim();
    let (verb, rest) = text.split_once(' ')?;
    match verb {
        "Blocking" => Some(
            rest.strip_prefix("waiting")
                .map_or_else(|| text.to_owned(), |tail| format!("Waiting{tail}")),
        ),
        "Compiling" | "Checking" => Some(text.split(" (").next().unwrap_or(text).to_owned()),
        "Downloading" | "Downloaded" | "Updating" | "Fetching" | "Locking" | "Waiting"
        | "Building" | "Linking" => Some(text.to_owned()),
        _ => None,
    }
}
