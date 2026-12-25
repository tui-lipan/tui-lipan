//! One private headless application per viewport. Only connect to the socket
//! created for this child, even when lipan itself runs inside a control session.

use serde_json::Value;
use std::ffi::OsString;
use std::fs::{DirBuilder, Permissions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::{SocketAddr, UnixStream};
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub(crate) struct Session<'a> {
    child: App,
    socket: BufReader<Socket<'a>>,
    sequence: u64,
    hello: Value,
    fault: Option<Fault>,
    duplicate_id: Option<String>,
    limit: Duration,
}

/// How the last request failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Fault {
    /// The app answered with this error and takes further requests.
    Refused(&'static str),
    /// The connection is gone, or its replies no longer line up.
    Lost,
}

#[derive(Debug)]
struct ReplyError {
    fault: Fault,
    duplicate_id: Option<String>,
    message: String,
}

impl ReplyError {
    fn lost(message: impl Into<String>) -> Self {
        Self {
            fault: Fault::Lost,
            duplicate_id: None,
            message: message.into(),
        }
    }
}

const REQUEST_LIMIT: Duration = Duration::from_secs(5);
/// The app answers late requests itself. Allow for that answer to arrive.
const REPLY_MARGIN: Duration = Duration::from_secs(1);
const REPLY_TIMEOUT: Duration = Duration::from_secs(6);

// Poll in short reads so that an interrupt ends a wait on a busy app promptly.
struct Socket<'a> {
    stream: UnixStream,
    cancel: &'a AtomicBool,
    deadline: Instant,
}

impl Read for Socket<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            match self.stream.read(buf) {
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    if self.cancel.load(Ordering::Relaxed) || Instant::now() >= self.deadline {
                        return Err(e);
                    }
                }
                result => {
                    self.deadline = Instant::now() + REPLY_TIMEOUT;
                    return result;
                }
            }
        }
    }
}

// Install the cleanup guard before connecting. A missing socket, rejected hello,
// failed assertion or stalled shutdown must not leave the application running.
struct App {
    process: Child,
    dir: tempfile::TempDir,
}

impl Drop for App {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

impl App {
    fn spawn(
        executable: &Path,
        args: &[OsString],
        viewport: &str,
        stderr: Stdio,
    ) -> io::Result<Self> {
        let dir = tempfile::Builder::new()
            .permissions(Permissions::from_mode(0o700))
            .tempdir()?;
        let root = dir.path();
        let socket = root.join("app.sock");
        SocketAddr::from_pathname(&socket).map_err(|_| {
            io::Error::other("control socket path is too long, set TMPDIR to a shorter path")
        })?;

        // The app still needs to be trusted. Keep the host's runtime lookup
        // paths and locale, clearing inherited capture and reload flags.
        let mut command = Command::new(std::path::absolute(executable)?);
        command.env_clear();
        for key in [
            "PATH",
            "LANG",
            "LC_ALL",
            "LD_LIBRARY_PATH",
            "DYLD_LIBRARY_PATH",
        ] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        for (key, name) in [
            ("XDG_CONFIG_HOME", "config"),
            ("XDG_CACHE_HOME", "cache"),
            ("XDG_DATA_HOME", "data"),
            ("XDG_STATE_HOME", "state"),
            ("XDG_RUNTIME_DIR", "runtime"),
            ("TMPDIR", "tmp"),
            ("TUI_LIPAN_AUTOMATION_ARTIFACTS", "artifacts"),
        ] {
            let path = root.join(name);
            DirBuilder::new().mode(0o700).create(&path)?;
            command.env(key, path);
        }
        let process = command
            .args(args)
            .current_dir(root)
            .env("HOME", root)
            .env("TUI_LIPAN_CONTROL", socket)
            .env("TUI_LIPAN_AUTOMATION_HEADLESS", "1")
            .env("TUI_LIPAN_AUTOMATION_VIEWPORT", viewport)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(stderr)
            .spawn()?;
        Ok(Self { process, dir })
    }

    fn connect(&mut self, cancel: &AtomicBool) -> io::Result<UnixStream> {
        let path = self.dir.path().join("app.sock");
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(io::Error::other("verification cancelled"));
            }
            if let Some(status) = self.process.try_wait()? {
                return Err(io::Error::other(format!(
                    "app exited before hello ({status})"
                )));
            }
            match UnixStream::connect(&path) {
                Ok(socket) => {
                    socket.set_read_timeout(Some(Duration::from_millis(100)))?;
                    socket.set_write_timeout(Some(REPLY_TIMEOUT))?;
                    return Ok(socket);
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                    ) => {}
                Err(e) => return Err(e),
            }
            if Instant::now() >= deadline {
                return Err(io::Error::other("app did not open a control socket in 10s"));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl<'a> Session<'a> {
    pub(crate) fn start(
        executable: &Path,
        args: &[OsString],
        viewport: &str,
        cancel: &'a AtomicBool,
        stderr: Stdio,
    ) -> Result<Self, String> {
        let mut child = App::spawn(executable, args, viewport, stderr)
            .map_err(|e| format!("could not launch headless app ({e})"))?;
        let stream = child
            .connect(cancel)
            .map_err(|e| format!("could not connect to headless app ({e})"))?;
        let mut session = Self {
            child,
            socket: BufReader::new(Socket {
                stream,
                cancel,
                deadline: Instant::now() + REPLY_TIMEOUT,
            }),
            sequence: 0,
            hello: Value::Null,
            fault: None,
            duplicate_id: None,
            limit: REQUEST_LIMIT,
        };
        session.hello = check_hello(&session.exchange("hello")?)?;
        Ok(session)
    }

    /// Whether the app was built with a control capability such as `png`.
    pub(crate) fn supports(&self, capability: &str) -> bool {
        self.hello[capability] == true
    }

    pub(crate) fn duplicate_id(&self) -> Option<&str> {
        self.duplicate_id.as_deref()
    }

    /// Why the last request failed, if it did.
    pub(crate) fn fault(&self) -> Option<Fault> {
        self.fault
    }

    /// Wait less for the remaining requests. A step already failed, and an app
    /// that hangs should not hold up its report.
    pub(super) fn hurry(&mut self) {
        self.limit = Duration::from_secs(2);
    }

    /// The exit status if the app has ended or ends within a second.
    pub(crate) fn exited(&mut self) -> Option<ExitStatus> {
        let deadline = Instant::now() + Duration::from_secs(1);
        loop {
            match self.child.process.try_wait() {
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                status => return status.ok().flatten(),
            }
        }
    }

    pub(crate) fn act(&mut self, script: &str) -> Result<(), String> {
        if script.contains(['\n', '\r']) {
            return Err("use semicolons to separate actions within one step".into());
        }
        self.exchange(&format!("act {script}")).map(|_| ())
    }

    pub(crate) fn snapshot(&mut self) -> Result<Value, String> {
        serde_json::from_slice(&self.exchange("snapshot json")?)
            .map_err(|_| "invalid semantic JSON snapshot".into())
    }

    pub(crate) fn screenshot(&mut self) -> Result<Vec<u8>, String> {
        self.exchange("snapshot png-bitmap").map_err(|error| {
            format!("{error}. Screenshots require tui-lipan with ui-snapshot-png and snapshot png-bitmap support")
        })
    }

    /// Run a DevTools query, which answers in JSON.
    pub(crate) fn query(&mut self, command: &str) -> Result<Value, String> {
        serde_json::from_slice(&self.exchange(command)?)
            .map_err(|_| "invalid diagnostic reply".into())
    }

    fn send(&mut self, command: &str) -> Result<String, ReplyError> {
        self.sequence += 1;
        let id = format!("verify-{}", self.sequence);
        let frame = format!("tui-lipan/1 {id} {} {command}\n", self.limit.as_millis());
        if frame.len() > 64 * 1024 {
            return Err(ReplyError {
                fault: Fault::Refused("REQUEST_TOO_LARGE"),
                duplicate_id: None,
                message: "control request exceeds 64 KiB, split the step".into(),
            });
        }
        let socket = self.socket.get_mut();
        socket.deadline = Instant::now() + self.limit + REPLY_MARGIN;
        socket
            .stream
            .write_all(frame.as_bytes())
            .map_err(disconnected)?;
        Ok(id)
    }

    fn exchange(&mut self, command: &str) -> Result<Vec<u8>, String> {
        let reply = self
            .send(command)
            .and_then(|id| read_reply(&mut self.socket, &id));
        self.fault = reply.as_ref().err().map(|error| error.fault);
        self.duplicate_id = None;
        reply.map_err(|error| {
            self.duplicate_id = error.duplicate_id;
            error.message
        })
    }

    pub(crate) fn finish(mut self) -> Result<(), String> {
        // The app may exit before its socket thread flushes the quit reply.
        // Its exit status is authoritative.
        let _ = self.send("quit");
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if let Some(status) = self.child.process.try_wait().map_err(|e| e.to_string())? {
                return if status.success() {
                    Ok(())
                } else {
                    Err(format!("headless app failed ({status})"))
                };
            }
            if Instant::now() >= deadline {
                return Err("headless app did not exit within 2s of quit".into());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

fn check_hello(bytes: &[u8]) -> Result<Value, String> {
    let hello: Value = serde_json::from_slice(bytes).map_err(|_| "invalid control hello")?;
    if hello.get("mcp").is_some() {
        return Err("restricted MCP session requires the approved MCP tools".into());
    }
    if hello["protocol"] != 1 || hello["controlled_clock"] != true {
        return Err("expected a headless control v1 session with a controlled clock".into());
    }
    if hello["semantic_json"] != true {
        return Err("enable the ui-snapshot-json feature on tui-lipan".into());
    }
    Ok(hello)
}

fn disconnected(e: io::Error) -> ReplyError {
    ReplyError::lost(format!("lost headless app connection ({})", e.kind()))
}

fn read_reply(mut socket: impl BufRead, id: &str) -> Result<Vec<u8>, ReplyError> {
    let mut line = String::new();
    socket
        .by_ref()
        .take(256)
        .read_line(&mut line)
        .map_err(disconnected)?;
    let fields = line.split_ascii_whitespace().collect::<Vec<_>>();
    let ["tui-lipan/1", reply_id, status, code, size] = fields.as_slice() else {
        return Err(ReplyError::lost("missing or malformed control reply"));
    };
    if !line.ends_with('\n') || *reply_id != id {
        return Err(ReplyError::lost("unexpected control reply"));
    }
    let size = size
        .parse::<usize>()
        .ok()
        .filter(|n| *n <= 16 * 1024 * 1024)
        .ok_or_else(|| ReplyError::lost("invalid control reply length"))?;
    let mut data = vec![0; size];
    socket.read_exact(&mut data).map_err(disconnected)?;
    let code = match *status {
        "ok" if *code == "-" => return Ok(data),
        "err" => *code,
        _ => return Err(ReplyError::lost("invalid control reply status")),
    };
    // The error payload can include user input. Report only known protocol codes.
    // A snapshot can refuse the entire tree. Extract only a validated ID
    // from the exact duplicate error, never arbitrary diagnostic text.
    let duplicate_id = match code {
        "SNAPSHOT_ERROR" | "DUPLICATE_AUTOMATION_ID" => std::str::from_utf8(&data)
            .ok()
            .and_then(|msg| msg.strip_prefix("duplicate automation ID `"))
            .and_then(|msg| msg.strip_suffix('`'))
            .filter(|id| tui_lipan::AutomationId::try_new(*id).is_ok())
            .map(str::to_owned),
        _ => None,
    };
    let (code, message) = match code {
        "NO_MATCH" => ("NO_MATCH", "no widget matches the selector"),
        "AMBIGUOUS_MATCH" => ("AMBIGUOUS_MATCH", "multiple widgets match the selector"),
        "NOT_ACTIONABLE" => (
            "NOT_ACTIONABLE",
            "target cannot do this now; see its enabled, actions and covered",
        ),
        "NOT_IN_VIEW" => ("NOT_IN_VIEW", "target is outside the viewport"),
        "DEADLINE_EXCEEDED" => ("DEADLINE_EXCEEDED", "action or wait timed out"),
        "SNAPSHOT_ERROR" if duplicate_id.is_some() => {
            ("DUPLICATE_AUTOMATION_ID", "duplicate automation ID")
        }
        "DUPLICATE_AUTOMATION_ID" => ("DUPLICATE_AUTOMATION_ID", "duplicate automation ID"),
        "MALFORMED_OPERATION" | "MALFORMED_REQUEST" => {
            ("MALFORMED_OPERATION", "invalid control script")
        }
        "BITMAP_TOO_LARGE" => (
            "BITMAP_TOO_LARGE",
            "resize to at most 65536 cells before taking a screenshot",
        ),
        "RESPONSE_TOO_LARGE" => ("RESPONSE_TOO_LARGE", "control reply exceeds 16 MiB"),
        _ => ("REJECTED", "headless app rejected the request"),
    };
    Err(ReplyError {
        fault: Fault::Refused(code),
        duplicate_id,
        message: message.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn child_writes_and_control_socket_stay_in_a_disposable_home() {
        let script = r#"
            test "$(pwd -P)" = "$(cd "$HOME" && pwd -P)"
            for path in "$XDG_CONFIG_HOME" "$XDG_CACHE_HOME" "$XDG_STATE_HOME" "$XDG_DATA_HOME" \
                "$XDG_RUNTIME_DIR" "$TMPDIR" "$TUI_LIPAN_AUTOMATION_ARTIFACTS"
            do
                test "${path%/*}" = "$HOME"
                : > "$path/test-write"
            done
            test "${TUI_LIPAN_CONTROL%/*}" = "$HOME"
        "#;
        let mut child = App::spawn(
            Path::new("/bin/sh"),
            &["-ec".into(), script.into()],
            "80x24",
            Stdio::null(),
        )
        .unwrap();
        let root = child.dir.path().to_owned();
        assert_eq!(root.metadata().unwrap().permissions().mode() & 0o077, 0);
        assert!(child.process.wait().unwrap().success());
        drop(child);
        assert!(!root.exists());
    }

    #[test]
    fn restricted_session_cannot_enable_developer_actions() {
        let hello = br#"{"protocol":1,"mcp":1,"controlled_clock":true,"semantic_json":true}"#;
        assert!(check_hello(hello).is_err());
    }

    #[test]
    fn reply_boundaries_and_errors_do_not_expose_app_input() {
        let mut frames = &b"tui-lipan/1 a ok - 3\nx\nytui-lipan/1 b err NO_MATCH 6\nsecret"[..];
        assert_eq!(read_reply(&mut frames, "a").unwrap(), b"x\ny");
        let refused = read_reply(&mut frames, "b").unwrap_err();
        assert_eq!(refused.fault, Fault::Refused("NO_MATCH"));
        assert!(!refused.message.contains("secret"));

        for reply in [
            "tui-lipan/1 other ok - 0\n",
            "tui-lipan/1 a ok - 2\nx",
            "tui-lipan/1 a ok - 0",
        ] {
            assert!(read_reply(reply.as_bytes(), "a").is_err());
        }
        let oversized = b"tui-lipan/1 a ok - 16777217\n"
            .as_slice()
            .chain(io::repeat(0));
        assert!(read_reply(BufReader::new(oversized), "a").is_err());
    }
}
