//! Build without competing for the app's terminal, and stop if the app quits.
use std::io::{self, Read, Seek};
use std::process::{Command, Output, Stdio};
use std::time::Duration;

pub(super) fn run(
    command: &mut Command,
    app: Option<&mut super::AppProcess<'_>>,
) -> io::Result<Output> {
    command.stdin(Stdio::null());
    let Some(app) = app else {
        return command.output();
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
        if app.try_wait()?.is_some() {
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
                "app exited during build",
            ));
        }
        std::thread::sleep(Duration::from_millis(50));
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
