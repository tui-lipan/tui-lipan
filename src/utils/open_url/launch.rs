//! Only validated URL schemes reach this layer. Pass the entire URL as one argument,
//! or as data in the environment when Windows interop needs PowerShell.
use std::io;
use std::process::{Command, Stdio};

pub(super) fn open(url: &str) -> io::Result<()> {
    if url.as_bytes().contains(&0) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "NUL in URL"));
    }
    #[cfg(windows)]
    {
        if ["WINEPREFIX", "WINELOADER", "WINEDEBUG"]
            .iter()
            .any(|key| std::env::var_os(key).is_some())
            && spawn(Command::new("winebrowser").arg(url)).is_ok()
        {
            return Ok(());
        }
        spawn(&mut powershell(url)).or_else(|_| spawn(Command::new("explorer.exe").arg(url)))
    }
    #[cfg(target_os = "macos")]
    {
        // macOS open dispatches the URL and reports Launch Services errors synchronously.
        let status = quiet(Command::new("/usr/bin/open").args(["--", url])).status()?;
        if status.success() {
            Ok(())
        } else {
            Err(io::Error::other(format!("open exited with {status}")))
        }
    }
    #[cfg(any(target_os = "ios", target_os = "visionos"))]
    {
        spawn(Command::new("uiopen").args(["--url", url]))
    }
    #[cfg(target_os = "haiku")]
    {
        spawn(Command::new("/bin/open").arg(url))
    }
    #[cfg(target_os = "redox")]
    {
        spawn(Command::new("launcher").arg(url))
    }
    #[cfg(not(any(
        windows,
        target_os = "macos",
        target_os = "ios",
        target_os = "visionos",
        target_os = "haiku",
        target_os = "redox"
    )))]
    {
        #[cfg(target_os = "linux")]
        if on_wsl() && spawn(&mut powershell(url)).is_ok() {
            return Ok(());
        }
        desktop(url, spawn)
    }
}

fn quiet(cmd: &mut Command) -> &mut Command {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
}

#[cfg(windows)]
fn spawn(cmd: &mut Command) -> io::Result<()> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x200;
    quiet(cmd)
        .creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP)
        .spawn()
        .map(drop)
}

#[cfg(all(unix, not(target_os = "macos")))]
#[allow(unsafe_code)]
fn spawn(cmd: &mut Command) -> io::Result<()> {
    use std::os::unix::process::CommandExt;
    // Keep an opener out of terminal job control, even if it reopens /dev/tty.
    // SAFETY: the post-fork child uses only async-signal-safe setsid and errno access.
    unsafe {
        quiet(cmd).pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    // A handler may live as long as the browser. Reserve its reaper first so
    // thread creation failure can't leave a zombie or launch two handlers.
    let (send, receive) = std::sync::mpsc::channel::<std::process::Child>();
    std::thread::Builder::new()
        .name("url-opener".into())
        .spawn(move || {
            if let Ok(mut child) = receive.recv() {
                let _ = child.wait();
            }
        })?;
    let _ = send.send(cmd.spawn()?);
    Ok(())
}

#[cfg(target_os = "linux")]
fn on_wsl() -> bool {
    static WSL: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        ["/proc/sys/kernel/osrelease", "/proc/version"]
            .iter()
            .any(|file| {
                std::fs::read_to_string(file)
                    .is_ok_and(|s| s.to_ascii_lowercase().contains("microsoft"))
            })
            && !std::path::Path::new("/.dockerenv").exists()
            && !std::fs::read_to_string("/proc/self/cgroup").is_ok_and(|s| s.contains("docker"))
    });
    *WSL
}

#[cfg(any(windows, target_os = "linux", test))]
fn powershell(url: &str) -> Command {
    let mut command = Command::new("powershell.exe");
    command
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "Start-Process -FilePath $env:TUI_LIPAN_URL",
        ])
        .env("TUI_LIPAN_URL", url);
    #[cfg(target_os = "linux")]
    {
        let mut forward = std::ffi::OsString::from("TUI_LIPAN_URL");
        if let Some(existing) = std::env::var_os("WSLENV").filter(|s| !s.is_empty()) {
            forward.push(":");
            forward.push(existing);
        }
        command.env("WSLENV", forward);
    }
    command
}

#[cfg(any(
    test,
    not(any(
        windows,
        target_os = "macos",
        target_os = "ios",
        target_os = "visionos",
        target_os = "haiku",
        target_os = "redox"
    ))
))]
fn desktop(url: &str, mut run: impl FnMut(&mut Command) -> io::Result<()>) -> io::Result<()> {
    run(Command::new("xdg-open").arg(url))
        .or_else(|_| run(Command::new("gio").args(["open", url])))
        .or_else(|_| run(Command::new("gnome-open").arg(url)))
        .or_else(|_| run(Command::new("kde-open").args(["--", url])))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;
    const URL: &str = "mailto:a@example.com?subject=ł & CC='foo';$x%20\n\"bar\"";

    #[test]
    fn desktop_fallback_stops_at_first_spawn_and_preserves_a_single_argument() {
        let mut calls = Vec::new();
        desktop(URL, |cmd| {
            calls.push(cmd.get_program().to_owned());
            let mut args = cmd.get_args();
            if cmd.get_program() == "gio" {
                assert_eq!(args.next(), Some(OsStr::new("open")));
            }
            assert_eq!(args.collect::<Vec<_>>(), [OsStr::new(URL)]);
            if calls.len() == 2 {
                Ok(())
            } else {
                Err(io::ErrorKind::NotFound.into())
            }
        })
        .unwrap();
        assert_eq!(calls, [OsStr::new("xdg-open"), OsStr::new("gio")]);
    }

    #[test]
    fn windows_dispatch_keeps_the_url_out_of_script_source() {
        let cmd = powershell(URL);
        assert!(
            cmd.get_args()
                .eq(powershell("https://example.com").get_args())
        );
        assert!(
            cmd.get_envs()
                .any(|(key, value)| key == "TUI_LIPAN_URL" && value == Some(OsStr::new(URL)))
        );
    }
}
