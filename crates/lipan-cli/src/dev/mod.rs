//! Supervise successive native builds. Only the child owns the terminal while it runs.
mod build;
mod compiler;
#[cfg(windows)]
mod console;
mod status;
mod watch;

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use tempfile::TempDir;
use watch::Watcher;

const HELP: &str = "lipan dev [cargo build options] [-- app arguments]

Watch a trusted Cargo project and reload its native TUI after successful builds.
Choose one executable with --bin NAME or --example NAME. The app keeps running
on compiler errors. Quit the app normally to stop watching.

  lipan dev --example dev_reload
  lipan dev -p my-app --bin editor -- --read-only

Redirect stderr to record build times, diagnostics and replacement PIDs.

Enables tui-lipan/dev-reload for this command. For a renamed dependency, pass
--features alias/dev-reload. Implement Component::save_reload_state and
Component::restore_reload_state to keep app data between builds.";

struct AppProcess<'a> {
    child: Child,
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

#[derive(Default)]
struct Stats {
    reloads: usize,
    rebuilding: Option<Instant>,
}

pub(super) fn run(mut args: Vec<OsString>) -> io::Result<()> {
    let app = if let Some(position) = args.iter().position(|arg| arg == "--") {
        args.drain(position..).skip(1).collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!("{HELP}");
        return Ok(());
    }

    if !args.iter().any(|arg| {
        arg.to_string_lossy()
            .split([',', ' '])
            .any(|name| name.ends_with("/dev-reload"))
    }) {
        args.push("--features".into());
        args.push("tui-lipan/dev-reload".into());
    }
    // Restore the original Windows console modes only after HeldScreen has
    // had a chance to write its final VT sequences.
    #[cfg(windows)]
    let console = console::Modes::enable();
    #[cfg(windows)]
    let continuous = console.is_some();
    #[cfg(not(windows))]
    let continuous = cfg!(unix) && io::stdout().is_terminal();
    status::heading(&args);
    let mut watcher = Watcher::new(&args)?;
    let mut executable = status::initial_build(&args)?;
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    let stopping = Arc::new(AtomicBool::new(false));
    #[cfg(unix)]
    {
        use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
        for signal in [SIGINT, SIGHUP, SIGTERM] {
            signal_hook::flag::register(signal, stopping.clone())?;
        }
    }
    let session = builder.prefix("lipan-dev-").tempdir()?;
    let log = session.path().join("build.log");
    File::create(&log)?;
    status::watching(watcher.root(), &log);
    let started = Instant::now();
    let mut stats = Stats::default();
    let mut screen = HeldScreen::default();
    let mut previous: Option<TempDir> = None;
    loop {
        let launch = tempfile::tempdir_in(session.path())?;
        let dir = launch.path();
        if continuous {
            File::create_new(dir.join("hold"))?;
        }
        if screen.0 {
            File::create_new(dir.join("resume"))?;
        }
        if let Some(old) = previous.take() {
            fs::rename(old.path().join("saved"), dir.join("restore"))?;
        }
        #[cfg(not(windows))]
        let program = &executable;
        #[cfg(windows)]
        let program = {
            // The Windows loader locks running images. Leave Cargo's output replaceable.
            let copy = dir.join("app.exe");
            fs::copy(&executable, &copy)?;
            copy
        };
        let child = Command::new(program)
            .args(&app)
            .env("TUI_LIPAN_DEV_RELOAD_V1", dir)
            .spawn()?;
        let mut app_process = AppProcess {
            child,
            dir,
            stopping: &stopping,
        };
        let outcome = supervise(&mut app_process, &log, &mut watcher, &args, &mut stats);
        if let Err(error) = &outcome {
            let _ = fs::write(&log, format!("Watching stopped. {error}"));
            let _ = File::create(dir.join("failed"));
            if !io::stderr().is_terminal() {
                eprintln!("lipan dev: watching stopped. {error}");
            }
        }
        // Even a watcher or disk error must not strand a raw-mode child.
        let status = loop {
            if let Some(status) = app_process.try_wait()? {
                break status;
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        let missed_start = screen.0 && !dir.join("ready").is_file();
        screen.0 = dir.join("held").is_file() || missed_start;
        if stopping.load(Ordering::Relaxed) {
            break;
        }
        let next = outcome?;
        if missed_start && !status.success() && io::stderr().is_terminal() {
            // Keep the app's original stderr/TTY semantics. Its startup output may
            // disappear with the alternate screen, so give a recovery path on exit.
            return Err(io::Error::other(format!(
                "replacement exited before it was ready ({status}). Run the same command with 2>dev.log to keep startup diagnostics."
            )));
        }
        if !status.success() {
            return Err(io::Error::other(format!("app exited with {status}")));
        }
        let Some(next) = next.filter(|_| dir.join("saved").is_file()) else {
            break;
        };
        executable = next;
        previous = Some(launch);
    }
    drop(screen);
    status::finished(stats.reloads, started.elapsed());
    Ok(())
}

fn supervise(
    child: &mut AppProcess<'_>,
    log: &Path,
    watcher: &mut Watcher,
    args: &[OsString],
    stats: &mut Stats,
) -> io::Result<Option<PathBuf>> {
    let dir = child.dir;
    fs::write(dir.join("starting"), child.child.id().to_string())?;
    fs::rename(dir.join("starting"), dir.join("owner"))?;
    let deadline = Instant::now() + Duration::from_secs(30);
    while !dir.join("ready").is_file() {
        if child.try_wait()?.is_some() {
            return Ok(None);
        }
        if Instant::now() >= deadline {
            return Err(io::Error::other(
                "no reload handshake. Use the native App runner with dev-reload enabled",
            ));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let detail = if let Some(start) = stats.rebuilding.take() {
        stats.reloads += 1;
        format!(
            " · reload #{} in {}",
            stats.reloads,
            status::elapsed(start.elapsed())
        )
    } else {
        String::new()
    };
    if !io::stderr().is_terminal() {
        eprintln!("lipan dev: ready (pid {}){detail}", child.child.id());
    }
    let _ = fs::remove_file(dir.join("restore"));
    let request = dir.join("reload");
    let mut next = None;
    while child.try_wait()?.is_none() {
        // Keep the built executable stable until the child accepts or declines it.
        if !request.exists() && watcher.changed() {
            if !io::stderr().is_terminal() {
                eprintln!(
                    "lipan dev: change detected · rebuilding {}",
                    status::target(args)
                );
            }
            let start = Instant::now();
            match build::build(args, Some(child), &mut |_| {}) {
                Ok(path) => {
                    // A normal quit during compilation wins the race against reload.
                    if child.try_wait()?.is_some() {
                        break;
                    }
                    stats.rebuilding = Some(start);
                    fs::write(
                        log,
                        format!(
                            "Built {} in {}\n",
                            path.display(),
                            status::elapsed(start.elapsed())
                        ),
                    )?;
                    File::create_new(&request)?;
                    next = Some(path);
                }
                Err(error) => {
                    if child.try_wait()?.is_some() {
                        break;
                    }
                    let diagnostic = format!(
                        "lipan dev build failed after {}\n{error}",
                        status::elapsed(start.elapsed())
                    );
                    fs::write(log, &diagnostic)?;
                    if !io::stderr().is_terminal() {
                        eprintln!("{diagnostic}");
                    }
                    File::create(dir.join("failed"))?;
                }
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(next)
}
