//! Supervise successive native builds. Only the child owns the terminal while it runs.
mod build;
mod compiler;
mod watch;

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, IsTerminal};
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
    let mut watcher = Watcher::new(&args)?;
    eprintln!("lipan dev: building…");
    let mut executable = build::build(&args, None)?;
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
    eprintln!(
        "lipan dev: watching for changes. Build log at {}",
        log.display()
    );

    File::create(&log)?;
    let mut previous: Option<TempDir> = None;
    loop {
        let launch = tempfile::tempdir_in(session.path())?;
        let dir = launch.path();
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
        let outcome = supervise(&mut app_process, &log, &mut watcher, &args);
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
        if stopping.load(Ordering::Relaxed) {
            return Ok(());
        }
        let next = outcome?;
        if !status.success() {
            return Err(io::Error::other(format!("app exited with {status}")));
        }
        let Some(next) = next.filter(|_| dir.join("saved").is_file()) else {
            return Ok(());
        };
        executable = next;
        previous = Some(launch);
    }
}

fn supervise(
    child: &mut AppProcess<'_>,
    log: &Path,
    watcher: &mut Watcher,
    args: &[OsString],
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
    if !io::stderr().is_terminal() {
        eprintln!("lipan dev: ready (pid {})", child.child.id());
    }
    let _ = fs::remove_file(dir.join("restore"));
    let request = dir.join("reload");
    let mut next = None;
    while child.try_wait()?.is_none() {
        // Keep the built executable stable until the child accepts or declines it.
        if !request.exists() && watcher.changed()? {
            if !io::stderr().is_terminal() {
                eprintln!("lipan dev: rebuilding…");
            }
            match build::build(args, Some(child)) {
                Ok(path) => {
                    // A normal quit during compilation wins the race against reload.
                    if child.try_wait()?.is_some() {
                        break;
                    }
                    fs::write(log, "Build succeeded\n")?;
                    File::create_new(&request)?;
                    next = Some(path);
                }
                Err(error) => {
                    if child.try_wait()?.is_some() {
                        break;
                    }
                    let diagnostic = format!("lipan dev build failed\n{error}");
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
