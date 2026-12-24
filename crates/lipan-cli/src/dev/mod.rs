//! Supervise successive native builds. Only the child owns the terminal while it runs.
mod build;
mod compiler;
#[cfg(windows)]
mod console;
mod diagnostic;
mod events;
mod launch;
#[cfg(unix)]
mod live;
mod options;
mod status;
#[cfg(unix)]
pub(super) use status::cancellable_build;
pub(super) use status::initial_build;
mod watch;

use events::Events;
use launch::Launch;
use options::Options;
use std::fs::{self, File};
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ExitStatus};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use tempfile::TempDir;
use watch::Watcher;

const HELP: &str = "lipan dev [options] [cargo build options] [-- app arguments]

Watch a trusted Cargo project and reload its native TUI after successful builds.
Choose one executable with --bin NAME or --example NAME. The app keeps running
on compiler errors. Quit the app normally to stop watching.

  --watch PATH         Also watch a file or directory relative to this directory (repeatable)
  --verify PATH        Check a scenario file or directory on each build (Unix)
  --json               With --verify, watch headlessly and stream JSONL to stdout
  --events-jsonl FILE  Write machine-readable events to a new file
  --explain-restore    Summarize restored and skipped state on stderr

  lipan dev --example dev_reload
  lipan dev --example todo --verify scenarios/ --json
  lipan dev -p my-app --bin editor -- --read-only

If a replacement fails before its first frame, retry the previous build once.
Redirect stderr to record build times, diagnostics and replacement PIDs.

Enables tui-lipan/dev-reload for this command. For a renamed dependency, pass
--features alias/dev-reload. Implement Component::save_reload_state and
Component::restore_reload_state to keep app data between builds.";

struct AppProcess<'a> {
    child: Child,
    #[cfg(unix)]
    original: Option<(File, rustix::termios::Termios)>,
    #[cfg(windows)]
    _modes: Option<console::Modes>,
    dir: &'a Path,
    stopping: &'a AtomicBool,
}

impl AppProcess<'_> {
    fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        if self.stopping.load(Ordering::Relaxed) {
            let _ = File::create_new(self.dir.join("stop"));
        }
        self.child.try_wait()
    }
}

// Between processes no terminal guard owns the alternate screen. Release it
// even on a failed rename, failed spawn or a replacement that never mounts.
#[derive(Default)]
struct HeldScreen(bool);

impl Drop for HeldScreen {
    fn drop(&mut self) {
        if self.0 {
            let mut out = io::stdout().lock();
            let _ = out.write_all(b"\x1b[0m\x1b[?1049l\x1b[?25h");
            let _ = out.flush();
        }
    }
}

pub(super) fn run(args: Vec<std::ffi::OsString>) -> io::Result<()> {
    let start = Instant::now();
    let mut options = Options::parse(args)?;
    let args = &mut options.cargo;
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!("{HELP}");
        return Ok(());
    }
    if !args.iter().any(|arg| {
        arg.to_string_lossy()
            .split([',', ' ', '='])
            .any(|name| name.ends_with("/dev-reload"))
    }) {
        args.push("--features".into());
        args.push("tui-lipan/dev-reload".into());
    }
    #[cfg(windows)]
    let console = console::Modes::enable();
    #[cfg(windows)]
    let continuous = console.is_some();
    #[cfg(not(windows))]
    let continuous = cfg!(unix) && io::stdout().is_terminal();
    if !options.json {
        status::heading(args);
    }
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    let session = builder.prefix("lipan-dev-").tempdir()?;
    let log = session.path().join("build.log");
    File::create(&log)?;
    let mut excluded = vec![session.path().to_owned()];
    excluded.extend(options.events.iter().cloned());
    let watcher = Watcher::with_paths(args, &options.watch, &excluded)?;
    #[cfg(unix)]
    let (watcher, live) = {
        let mut watcher = watcher;
        let live = options
            .verify
            .as_deref()
            .map(|path| live::Live::new(path, &options.app, args, &mut watcher))
            .transpose()?;
        (watcher, live)
    };
    let mut events = Events::new(options.events.as_deref(), options.explain, start)?;
    events.stdout = options.json;
    let mut supervisor = Supervisor {
        options,
        #[cfg(unix)]
        live,
        events,
        watcher,
        log,
        continuous,
        stopping: Arc::new(AtomicBool::new(false)),
        reloads: 0,
        startup_error: None,
    };
    let result = supervisor.run(&session);
    supervisor.events.finish();
    if let Some(message) = supervisor.startup_error
        && io::stderr().is_terminal()
    {
        let _ = writeln!(io::stderr(), "lipan dev: {message}");
    }
    result
}

struct Supervisor {
    options: Options,
    #[cfg(unix)]
    live: Option<live::Live>,
    events: Events,
    watcher: Watcher,
    log: PathBuf,
    continuous: bool,
    stopping: Arc<AtomicBool>,
    reloads: usize,
    startup_error: Option<String>,
}

impl Supervisor {
    #[cfg(unix)]
    fn register_signals(&self) -> io::Result<()> {
        use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
        for signal in [SIGINT, SIGHUP, SIGTERM] {
            signal_hook::flag::register(signal, self.stopping.clone())?;
        }
        Ok(())
    }

    fn run(&mut self, session: &TempDir) -> io::Result<()> {
        self.events.build(&[]);
        #[cfg(unix)]
        if self.options.json {
            self.register_signals()?;
            return self.headless(session.path());
        }
        let mut executable = status::initial_build(&self.options.cargo)
            .inspect_err(|_| self.events.note("build_failed"))?;
        self.events.note("build_succeeded");
        #[cfg(unix)]
        self.register_signals()?;
        status::watching(self.watcher.root(), &self.log);
        let started = Instant::now();
        let mut screen = HeldScreen::default();
        let mut previous: Option<TempDir> = None;
        let mut recovering = false;
        let mut build_start = started;
        let stopping = self.stopping.clone();
        let app_args = std::mem::take(&mut self.options.app);
        while !stopping.load(Ordering::Relaxed) {
            let launch = tempfile::tempdir_in(session.path())?;
            let dir = launch.path();
            let config = Launch {
                dir,
                args: &app_args,
                stopping: &stopping,
                continuous: self.continuous,
            };
            let mut app = match config.start(
                &executable,
                previous.as_ref().map(TempDir::path),
                &mut screen,
                &mut self.events,
            ) {
                Ok(Some(app)) => app,
                Ok(None) => break,
                Err(err) => {
                    self.events.pid = None;
                    self.events.note("startup_failed");
                    if stopping.load(Ordering::Relaxed) {
                        break;
                    }
                    let Some(old) = &previous else {
                        return Err(err);
                    };
                    if recovering {
                        return Err(io::Error::other(format!(
                            "previous build also failed to start: {err}"
                        )));
                    }
                    let message =
                        format!("Replacement failed. Retrying the previous build.\n{err}");
                    let _ = fs::write(&self.log, &message);
                    if !io::stderr().is_terminal() {
                        let _ = writeln!(io::stderr(), "lipan dev: {message}");
                    }
                    self.startup_error = Some(message);
                    executable = old.path().join("app.exe");
                    recovering = true;
                    continue;
                }
            };
            let replacement = previous.take().is_some();
            self.events.ready(dir, recovering);
            #[cfg(unix)]
            if !recovering && let Some(live) = &mut self.live {
                // Use the accepted copy. Another Cargo invocation may replace
                // the original while a verification is still running.
                live.ready(dir.join("app.exe"));
            }
            let detail = if recovering {
                if let Some(message) = &self.startup_error {
                    let _ = diagnostic::notify(dir, message);
                }
                format!(
                    " · recovered previous build in {}",
                    status::elapsed(build_start.elapsed())
                )
            } else if replacement {
                self.startup_error = None;
                self.reloads += 1;
                format!(
                    " · reload #{} in {}",
                    self.reloads,
                    status::elapsed(build_start.elapsed())
                )
            } else {
                String::new()
            };
            if !io::stderr().is_terminal() {
                let _ = writeln!(
                    io::stderr(),
                    "lipan dev: ready (pid {}){detail}",
                    app.child.id()
                );
            }
            recovering = false;
            let outcome = self.watch(&mut app);
            #[cfg(unix)]
            if let Some(live) = &mut self.live {
                live.cancel(&mut self.events);
            }
            if let Err(error) = &outcome {
                let message = format!("Watching stopped. {error}");
                let _ = fs::write(&self.log, &message);
                let _ = diagnostic::notify(dir, &message);
                if !io::stderr().is_terminal() {
                    let _ = writeln!(io::stderr(), "lipan dev: {message}");
                }
            }
            // Even a watcher or disk error must not strand a raw-mode child.
            let status = loop {
                if let Some(status) = app.try_wait()? {
                    break status;
                }
                std::thread::sleep(Duration::from_millis(100));
            };
            drop(app);
            screen.0 = dir.join("held").is_file();
            self.events.pid = None;
            if stopping.load(Ordering::Relaxed) {
                break;
            }
            let next = outcome?;
            if !status.success() {
                self.events.note("app_failed");
                return Err(io::Error::other(format!("app exited with {status}")));
            }
            let Some((path, start)) = next.filter(|_| dir.join("saved").is_file()) else {
                break;
            };
            self.events.note("checkpoint_saved");
            build_start = start;
            executable = path;
            previous = Some(launch);
        }
        drop(screen);
        status::finished(self.reloads, started.elapsed());
        Ok(())
    }

    fn watch(&mut self, child: &mut AppProcess<'_>) -> io::Result<Option<(PathBuf, Instant)>> {
        let request = child.dir.join("reload");
        let mut next = None;
        while child.try_wait()?.is_none() {
            if next.is_some() && !request.exists() {
                self.events.note("checkpoint_failed");
                next = None;
            }
            if next.is_none()
                && let Some(paths) = self.watcher.changes()
            {
                #[cfg(unix)]
                if let Some(live) = &mut self.live
                    && live.changed(&paths, &mut self.options.cargo, &mut self.events)
                {
                    continue;
                }
                let start = Instant::now();
                self.events.build(&paths);
                let args = &self.options.cargo;
                if !io::stderr().is_terminal() {
                    let _ = writeln!(
                        io::stderr(),
                        "lipan dev: change detected · rebuilding {}",
                        status::target(args)
                    );
                }
                let result = build::build(
                    args,
                    Some(&mut || Ok(child.try_wait()?.is_some())),
                    &mut |_| {},
                );
                // Quitting during compilation wins the race against reload.
                if child.try_wait()?.is_some() {
                    break;
                }
                if self.watcher.superseded() {
                    self.events.note("superseded");
                    continue;
                }
                let elapsed = status::elapsed(start.elapsed());
                match result {
                    Ok(path) => {
                        self.events.note("build_succeeded");
                        fs::write(
                            &self.log,
                            format!("Built {} in {elapsed}\n", path.display()),
                        )?;
                        File::create_new(&request)?;
                        self.events.note("checkpoint_requested");
                        next = Some((path, start));
                    }
                    Err(error) => {
                        let diagnostic = format!("lipan dev build failed after {elapsed}\n{error}");
                        fs::write(&self.log, &diagnostic)?;
                        if !io::stderr().is_terminal() {
                            let _ = writeln!(io::stderr(), "{diagnostic}");
                        }
                        self.events.note("build_failed");
                        diagnostic::notify(child.dir, &diagnostic)?;
                    }
                }
            }
            if next.is_some() {
                std::thread::sleep(Duration::from_millis(10));
            } else {
                #[cfg(unix)]
                if let Some(live) = &mut self.live {
                    live.poll(
                        &mut self.watcher,
                        &mut self.events,
                        &self.log,
                        Some(child.dir),
                    );
                }
                self.watcher.wait();
            }
        }
        Ok(next)
    }
}
