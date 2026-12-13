//! The Program Resume Protocol (OSC 7577), revision 0.6.
//!
//! A program tells the terminal it runs in how to start it again after the terminal restarts: an
//! argument vector and, optionally, a working directory. The terminal puts a random token in the
//! environment of each pseudo-terminal's first process, and a report carries a SHA-256 over its
//! body and that token, so output the program did not write (a `cat`ed file, a remote shell) cannot
//! create a record.
//!
//! This module is the protocol without any I/O, for both ends:
//!
//! - A program encodes reports with [`encode_report`] and [`encode_clear`]. Applications built on
//!   tui-lipan use [`Context::set_program_resume`](crate::Context::set_program_resume), which reads
//!   the token from the environment and writes the report with the next frame.
//! - A terminal verifies them with [`verify_report`]. A terminal widget does this for you once it is
//!   given a token; see `TerminalScreen::set_program_resume_token` (feature `terminal`).
//!
//! Verifying a report never decides whether its command runs. A verified report proves only that
//! a holder of the pane's token wrote it; ownership checks, records and restoring are the host's.

use std::fmt;
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use sha2::{Digest, Sha256};

/// The environment variable a terminal sets in each pseudo-terminal's first process.
pub const TOKEN_ENV: &str = "OSC7577_TOKEN";

/// The specification revision this module implements.
pub const REVISION: &str = "0.6";

/// The longest whole sequence a terminal widget accepts, from `ESC ]` through the terminator.
///
/// The protocol guarantees acceptance up to 2048 bytes; a longer report is ignored.
pub const MAX_SEQUENCE_BYTES: usize = 4096;

/// The most `argv` elements a terminal widget accepts. The protocol guarantees 64.
pub const MAX_ARGV: usize = 256;

/// How far a report's `time` may be from the terminal's clock, in seconds.
pub const TIME_WINDOW_SECS: u64 = 60;

/// The sizes every terminal must accept. [`encode_report`] refuses a report beyond them, since a
/// terminal may reject it and the program would not learn of it.
pub const PORTABLE_SEQUENCE_BYTES: usize = 2048;
/// See [`PORTABLE_SEQUENCE_BYTES`].
pub const PORTABLE_ARGV: usize = 64;

const PREFIX: &[u8] = b"\x1b]7577;";
const TERMINATOR: &[u8] = b"\x1b\\";
const MAC_KEY: &[u8] = b":mac=";
const MAC_HEX: usize = 64;
/// Keys this implementation understands, for `need`.
const IMPLEMENTED: &[&str] = &["pid", "time", "mac", "argv", "cwd", "clear", "need"];

/// The secret a terminal shares with the first process of one pseudo-terminal.
///
/// `Debug` never prints the value: it is the capability to create records.
#[derive(Clone, PartialEq, Eq)]
pub struct ProgramResumeToken(Arc<str>);

impl ProgramResumeToken {
    /// A token from 22 to 64 characters of `[A-Za-z0-9_-]`, or `None`.
    pub fn parse(value: &str) -> Option<Self> {
        ((22..=64).contains(&value.len())
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'))
        .then(|| Self(value.into()))
    }

    /// The token the terminal gave this process, if it supports the protocol.
    pub fn from_env() -> Option<Self> {
        Self::parse(&std::env::var(TOKEN_ENV).ok()?)
    }

    /// A new token from the operating system's random source: 32 characters, 192 bits.
    #[cfg(feature = "terminal-core")]
    pub fn generate() -> std::io::Result<Self> {
        let mut bytes = [0_u8; 24];
        getrandom::fill(&mut bytes).map_err(std::io::Error::other)?;
        Ok(Self(
            base64::engine::general_purpose::URL_SAFE_NO_PAD
                .encode(bytes)
                .into(),
        ))
    }

    /// The value, to put in a child's environment as [`TOKEN_ENV`]. Never write it anywhere else.
    pub fn expose(&self) -> &str {
        &self.0
    }

    fn mac(&self, body: &[u8]) -> [u8; MAC_HEX] {
        let mut hash = Sha256::new();
        hash.update(body);
        hash.update(b":");
        hash.update(self.0.as_bytes());
        let mut hex = [0_u8; MAC_HEX];
        for (index, byte) in hash.finalize().into_iter().enumerate() {
            hex[2 * index] = HEX[usize::from(byte >> 4)];
            hex[2 * index + 1] = HEX[usize::from(byte & 0xf)];
        }
        hex
    }
}

const HEX: &[u8; 16] = b"0123456789abcdef";

impl fmt::Debug for ProgramResumeToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ProgramResumeToken(..)")
    }
}

/// Which operating system's rules decide what an absolute path and a bare command name are.
///
/// Paths in a report are paths on the machine where the program and the terminal run, so a
/// terminal checks them with [`PathStyle::HOST`]. The other style exists for tests and tools.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathStyle {
    /// `/` starts an absolute path, and a bare name has no `/`.
    Posix,
    /// A drive letter (`C:\`, `C:/`) or a network share (`\\server\share`) starts an absolute path,
    /// and a bare name has no `/`, no `\` and no drive letter.
    Windows,
}

impl PathStyle {
    /// The style of the machine this runs on.
    pub const HOST: Self = if cfg!(windows) {
        Self::Windows
    } else {
        Self::Posix
    };

    /// Whether `path` is absolute. `\code`, `/code`, `C:code` and `/C:/code` are not, on Windows.
    pub fn is_absolute(self, path: &str) -> bool {
        match self {
            Self::Posix => path.starts_with('/'),
            Self::Windows => {
                let bytes = path.as_bytes();
                path.starts_with(r"\\")
                    || (bytes.len() >= 3
                        && bytes[0].is_ascii_alphabetic()
                        && bytes[1] == b':'
                        && matches!(bytes[2], b'\\' | b'/'))
            }
        }
    }

    /// Whether `name` is a command looked up on `PATH`: not empty, no separator, no drive letter,
    /// and not something a program would read as an option.
    pub fn is_bare_command(self, name: &str) -> bool {
        if name.is_empty() || name.starts_with('-') || name.contains('/') {
            return false;
        }
        match self {
            Self::Posix => true,
            Self::Windows => {
                let bytes = name.as_bytes();
                let drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
                !name.contains('\\') && !drive
            }
        }
    }
}

/// How to start a program again: its arguments, the first naming the program, and optionally the
/// directory to start it in.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(
    feature = "terminal-core-serde",
    derive(serde::Serialize, serde::Deserialize)
)]
pub struct ProgramResume {
    argv: Vec<String>,
    cwd: Option<String>,
}

impl ProgramResume {
    /// Resume with `argv`. The first element is a bare command name, looked up on `PATH` when the
    /// terminal resumes, or an absolute path. Report an absolute path when it matters which
    /// executable a name resolves to, such as an interpreter in a virtual environment.
    ///
    /// Keep every option that limits what the program may do. A command that drops one comes back
    /// with more permissions than the program that reported it.
    pub fn new<I, S>(argv: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            argv: argv.into_iter().map(Into::into).collect(),
            cwd: None,
        }
    }

    /// Start in `cwd`, an absolute path. A terminal does not resume a report whose directory no
    /// longer exists.
    pub fn cwd(mut self, cwd: impl Into<String>) -> Self {
        self.cwd = Some(cwd.into());
        self
    }

    /// The arguments, the program first.
    pub fn argv(&self) -> &[String] {
        &self.argv
    }

    /// The working directory, when the report named one.
    pub fn working_directory(&self) -> Option<&str> {
        self.cwd.as_deref()
    }

    /// Whether every terminal can carry this command, checked as `style` reads paths.
    pub fn validate(&self, style: PathStyle) -> Result<(), ProgramResumeError> {
        let Some(program) = self.argv.first() else {
            return Err(ProgramResumeError::EmptyArgv);
        };
        if self
            .argv
            .iter()
            .chain(&self.cwd)
            .any(|text| text.chars().any(char::is_control))
        {
            return Err(ProgramResumeError::ControlCharacter);
        }
        if !style.is_bare_command(program) && !style.is_absolute(program) {
            return Err(ProgramResumeError::Program);
        }
        if self
            .cwd
            .as_deref()
            .is_some_and(|cwd| !style.is_absolute(cwd))
        {
            return Err(ProgramResumeError::RelativeCwd);
        }
        Ok(())
    }
}

/// Why a command cannot be reported.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ProgramResumeError {
    /// There is no program to run.
    #[error("the command is empty")]
    EmptyArgv,
    /// The first element is neither a bare command name nor an absolute path.
    #[error("the program must be a bare command name or an absolute path")]
    Program,
    /// The working directory is not an absolute path.
    #[error("the working directory must be an absolute path")]
    RelativeCwd,
    /// An argument or the directory contains a control character, which no report can carry.
    #[error("the command contains a control character")]
    ControlCharacter,
    /// The report is larger than every terminal must accept.
    #[error("the command is too long to report")]
    TooLarge,
}

/// The `OSC 7577` sequence that records `resume` for process `pid`, made at Unix time `time`.
///
/// `resume` is checked with [`PathStyle::HOST`]. A command that cannot be reported should be
/// withdrawn with [`encode_clear`] instead, so the terminal does not resume an older one.
pub fn encode_report(
    resume: &ProgramResume,
    pid: u32,
    time: u64,
    token: &ProgramResumeToken,
) -> Result<Vec<u8>, ProgramResumeError> {
    resume.validate(PathStyle::HOST)?;
    if resume.argv.len() > PORTABLE_ARGV {
        return Err(ProgramResumeError::TooLarge);
    }
    let mut body = format!("pid={pid}:time={time}:argv=");
    for (index, arg) in resume.argv.iter().enumerate() {
        if index > 0 {
            body.push(',');
        }
        STANDARD.encode_string(arg, &mut body);
    }
    if let Some(cwd) = &resume.cwd {
        body.push_str(":cwd=");
        STANDARD.encode_string(cwd, &mut body);
    }
    let sequence = seal(body.as_bytes(), token);
    if sequence.len() > PORTABLE_SEQUENCE_BYTES {
        return Err(ProgramResumeError::TooLarge);
    }
    Ok(sequence)
}

/// The `OSC 7577` sequence that withdraws process `pid`'s record, made at Unix time `time`.
///
/// Send it when the user ends the program. Never send it because the program is exiting on
/// `SIGHUP`, `SIGTERM` or the loss of its terminal: that is how a terminal shuts down, and the
/// record is what brings the program back.
pub fn encode_clear(pid: u32, time: u64, token: &ProgramResumeToken) -> Vec<u8> {
    seal(format!("pid={pid}:time={time}:clear=1").as_bytes(), token)
}

/// The sequence carrying `body` and its `mac`, without checking `body` at all.
pub(crate) fn seal(body: &[u8], token: &ProgramResumeToken) -> Vec<u8> {
    let mut sequence =
        Vec::with_capacity(PREFIX.len() + body.len() + MAC_KEY.len() + MAC_HEX + TERMINATOR.len());
    sequence.extend_from_slice(PREFIX);
    sequence.extend_from_slice(body);
    sequence.extend_from_slice(MAC_KEY);
    sequence.extend_from_slice(&token.mac(body));
    sequence.extend_from_slice(TERMINATOR);
    sequence
}

/// What a verified report asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProgramResumeAction {
    /// Record this command for the owner, replacing its previous one.
    Set(ProgramResume),
    /// Remove the owner's record.
    Clear,
}

/// A report whose `mac` and `time` checked out and whose fields are well formed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedProgramResume {
    /// The process the record belongs to. It may differ from the process that wrote the report,
    /// and any holder of the token can name any process, so it identifies; it does not authorize.
    pub pid: u32,
    /// When the report was made, in Unix seconds.
    pub time: u64,
    /// What the report asks for.
    pub action: ProgramResumeAction,
}

/// Why an authenticated report was not accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ProgramResumeRejection {
    /// A pair is not `key=value` in the protocol's character set.
    Malformed,
    /// A key appears twice.
    RepeatedKey,
    /// A required key is missing, or both or neither of `argv` and `clear` are present.
    MissingKey,
    /// A value does not fit its key.
    InvalidValue,
    /// `argv` has more elements than this terminal accepts.
    TooManyArguments,
    /// `need` names a key this terminal does not implement.
    UnimplementedNeed,
    /// `argv` or `cwd` is not valid base64 of UTF-8 text without control characters.
    InvalidText,
    /// The program is neither a bare command name nor an absolute path.
    InvalidProgram,
    /// The working directory is not an absolute path.
    RelativeCwd,
}

/// The outcome of [`verify_report`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProgramResumeVerdict {
    /// The report could not have come from a holder of the token, or is too old. It must change
    /// nothing, since nothing is known about who sent it.
    Ignored,
    /// A holder of the token sent a report that is not acceptable. The host removes every record
    /// of `pid`, when there is one: a refused new command must not leave the old one in place.
    Rejected {
        /// The owner named by the report, when it named one this terminal can represent.
        pid: Option<u32>,
        /// What was wrong.
        reason: ProgramResumeRejection,
    },
    /// The report is authentic and well formed. Whether to accept it is still the host's call.
    Verified(VerifiedProgramResume),
}

/// Check one report body, the bytes after `OSC 7577;` and before the terminator, as the terminal
/// that issued `token` reads it at Unix time `now`.
///
/// `mac` and `time` are checked first, over the bytes exactly as received; anything that fails
/// them is [`Ignored`](ProgramResumeVerdict::Ignored). Paths are judged with `style`, normally
/// [`PathStyle::HOST`]. The per-owner ordering rule, that a report older than the last one
/// accepted for its owner is ignored, needs the host's records and is left to it.
pub fn verify_report(
    body: &[u8],
    token: &ProgramResumeToken,
    now: u64,
    style: PathStyle,
) -> ProgramResumeVerdict {
    let Some(signed) = authenticated(body, token) else {
        return ProgramResumeVerdict::Ignored;
    };
    // Authentic bytes from the token's holder are ASCII by the value grammar, or malformed.
    let Ok(signed) = std::str::from_utf8(signed) else {
        return ProgramResumeVerdict::Rejected {
            pid: None,
            reason: ProgramResumeRejection::Malformed,
        };
    };
    let Some(time) = unique_number(signed, "time") else {
        return ProgramResumeVerdict::Ignored;
    };
    if time.abs_diff(now) > TIME_WINDOW_SECS {
        return ProgramResumeVerdict::Ignored;
    }
    let pid = unique_number(signed, "pid").and_then(|pid| u32::try_from(pid).ok());
    match decode(signed, time, style) {
        Ok(report) => ProgramResumeVerdict::Verified(report),
        Err(reason) => ProgramResumeVerdict::Rejected { pid, reason },
    }
}

/// The signed part of `body`, when its final `mac` is the token's over exactly those bytes.
fn authenticated<'a>(body: &'a [u8], token: &ProgramResumeToken) -> Option<&'a [u8]> {
    let split = body.len().checked_sub(MAC_KEY.len() + MAC_HEX)?;
    let (signed, tail) = body.split_at(split);
    let received = tail.strip_prefix(MAC_KEY)?;
    let expected = token.mac(signed);
    // Compared in full whatever differs first, so the time taken says nothing about the digest.
    let difference = expected
        .iter()
        .zip(received)
        .fold(0_u8, |acc, (a, b)| acc | (a ^ b));
    (difference == 0).then_some(signed)
}

/// `[1-9][0-9]*` under `key`, when the key appears exactly once and the value fits.
fn unique_number(body: &str, key: &str) -> Option<u64> {
    let mut found = None;
    for pair in body.split(':') {
        let Some((name, value)) = pair.split_once('=') else {
            continue;
        };
        if name != key {
            continue;
        }
        if found.is_some() {
            return None;
        }
        found = Some(value);
    }
    number(found?)
}

fn number(value: &str) -> Option<u64> {
    if value.is_empty() || value.starts_with('0') || !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
}

fn decode(
    signed: &str,
    time: u64,
    style: PathStyle,
) -> Result<VerifiedProgramResume, ProgramResumeRejection> {
    use ProgramResumeRejection as Reject;
    let mut fields: Vec<(&str, &str)> = Vec::new();
    for pair in signed.split(':') {
        let (key, value) = pair.split_once('=').ok_or(Reject::Malformed)?;
        let key_ok = !key.is_empty() && key.bytes().all(|b| b.is_ascii_lowercase());
        let value_ok = value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.,+/=-".contains(&b));
        if !key_ok || !value_ok {
            return Err(Reject::Malformed);
        }
        if fields.iter().any(|(seen, _)| *seen == key) {
            return Err(Reject::RepeatedKey);
        }
        fields.push((key, value));
    }
    let field = |key: &str| {
        fields
            .iter()
            .find(|(name, _)| *name == key)
            .map(|(_, v)| *v)
    };
    if let Some(need) = field("need") {
        let mut keys = need.split(',');
        if need.is_empty() || keys.any(|key| !IMPLEMENTED.contains(&key)) {
            return Err(Reject::UnimplementedNeed);
        }
    }
    let pid = field("pid").ok_or(Reject::MissingKey)?;
    let pid = number(pid)
        .and_then(|pid| u32::try_from(pid).ok())
        .ok_or(Reject::InvalidValue)?;
    let action = match (field("argv"), field("clear")) {
        (Some(_), Some(_)) | (None, None) => return Err(Reject::MissingKey),
        (None, Some("1")) => ProgramResumeAction::Clear,
        (None, Some(_)) => return Err(Reject::InvalidValue),
        (Some(argv), None) => {
            if argv.split(',').count() > MAX_ARGV {
                return Err(Reject::TooManyArguments);
            }
            let argv = argv.split(',').map(text).collect::<Result<Vec<_>, _>>()?;
            if !style.is_bare_command(&argv[0]) && !style.is_absolute(&argv[0]) {
                return Err(Reject::InvalidProgram);
            }
            let cwd = field("cwd").map(text).transpose()?;
            if cwd.as_deref().is_some_and(|cwd| !style.is_absolute(cwd)) {
                return Err(Reject::RelativeCwd);
            }
            ProgramResumeAction::Set(ProgramResume { argv, cwd })
        }
    };
    Ok(VerifiedProgramResume { pid, time, action })
}

/// One base64 value, as UTF-8 without control characters.
fn text(value: &str) -> Result<String, ProgramResumeRejection> {
    // Padding is optional, but present padding must be the exact amount: a padded value has a
    // length that is a multiple of four.
    let engine = if value.ends_with('=') {
        &STANDARD
    } else {
        &STANDARD_NO_PAD
    };
    let bytes = engine
        .decode(value)
        .map_err(|_| ProgramResumeRejection::InvalidText)?;
    let text = String::from_utf8(bytes).map_err(|_| ProgramResumeRejection::InvalidText)?;
    if text.chars().any(char::is_control) {
        return Err(ProgramResumeRejection::InvalidText);
    }
    Ok(text)
}

/// What this process last told its own terminal, for the app side.
///
/// A process has one terminal and one PID, so this is process-wide, like the terminal itself.
/// [`Context::set_program_resume`](crate::Context::set_program_resume) changes what is wanted; the
/// runner writes the difference between frames, and again after the terminal was handed to
/// another program, which could have reported in this process's place.
pub(crate) mod reporter {
    use std::sync::Mutex;

    use super::{ProgramResume, ProgramResumeToken, encode_clear, encode_report};

    #[derive(Default)]
    enum Told {
        /// Nothing this run, or the terminal was handed away since: it may hold any record.
        #[default]
        Unknown,
        Nothing,
        Resume(ProgramResume),
    }

    #[derive(Default)]
    struct Reporter {
        /// Read from the environment once, on first use.
        token: Option<Option<ProgramResumeToken>>,
        wanted: Option<ProgramResume>,
        /// The app asked for its record to go, so a terminal that may hold one hears `clear`.
        clear: bool,
        told: Told,
    }

    static REPORTER: Mutex<Option<Reporter>> = Mutex::new(None);

    fn with<T>(f: impl FnOnce(&mut Reporter) -> T) -> T {
        let mut guard = REPORTER.lock().unwrap_or_else(|poison| poison.into_inner());
        f(guard.get_or_insert_with(Reporter::default))
    }

    pub(crate) fn set(resume: ProgramResume) {
        with(|r| {
            r.wanted = Some(resume);
            r.clear = false;
        });
    }

    pub(crate) fn clear() {
        with(|r| {
            r.wanted = None;
            r.clear = true;
        });
    }

    /// The terminal was handed to another program and is back. Report again.
    pub(crate) fn host_forgot() {
        with(|r| r.told = Told::Unknown);
    }

    /// Whether [`take_output`] has something to write.
    pub(crate) fn pending() -> bool {
        with(|r| r.output_needed())
    }

    /// The sequence to write now, if any, taken as written.
    pub(crate) fn take_output() -> Option<Vec<u8>> {
        with(|r| {
            if !r.output_needed() {
                return None;
            }
            let token = r
                .token
                .get_or_insert_with(ProgramResumeToken::from_env)
                .clone()?;
            let pid = std::process::id();
            let time = web_time::SystemTime::now()
                .duration_since(web_time::UNIX_EPOCH)
                .map_or(0, |elapsed| elapsed.as_secs());
            r.clear = false;
            if let Some(wanted) = &r.wanted
                && let Ok(report) = encode_report(wanted, pid, time, &token)
            {
                r.told = Told::Resume(wanted.clone());
                return Some(report);
            }
            // Nothing is wanted, or what is wanted cannot be reported: either way, the terminal
            // must not resume an older command.
            r.wanted = None;
            r.told = Told::Nothing;
            Some(encode_clear(pid, time, &token))
        })
    }

    impl Reporter {
        fn output_needed(&self) -> bool {
            if matches!(self.token, Some(None)) {
                return false;
            }
            match (&self.wanted, &self.told) {
                (Some(wanted), Told::Resume(told)) => wanted != told,
                (Some(_), _) => true,
                (None, Told::Resume(_)) => true,
                (None, Told::Unknown) => self.clear,
                (None, Told::Nothing) => false,
            }
        }
    }

    #[cfg(test)]
    fn reset_for_test(token: Option<ProgramResumeToken>) {
        let mut guard = REPORTER.lock().unwrap_or_else(|poison| poison.into_inner());
        *guard = Some(Reporter {
            token: Some(token),
            ..Reporter::default()
        });
    }

    /// The one test of this process-wide state, so no other test races it.
    #[test]
    fn reports_follow_what_the_app_wants_and_what_the_terminal_may_hold() {
        use super::{ProgramResumeAction, ProgramResumeVerdict, verify_report};
        let token = ProgramResumeToken::parse("reporter-test-token-0123").unwrap();
        let read = |sequence: Vec<u8>| {
            let body = &sequence[super::PREFIX.len()..sequence.len() - super::TERMINATOR.len()];
            let now = web_time::SystemTime::now()
                .duration_since(web_time::UNIX_EPOCH)
                .unwrap()
                .as_secs();
            match verify_report(body, &token, now, super::PathStyle::HOST) {
                ProgramResumeVerdict::Verified(report) => {
                    assert_eq!(report.pid, std::process::id());
                    report.action
                }
                other => panic!("{other:?}"),
            }
        };
        let resume = ProgramResume::new(["app", "--session", "s1"]);

        // A process started by a terminal's restore owns that record before it reports, so a
        // user's quit clears it even though this run never reported.
        reset_for_test(Some(token.clone()));
        clear();
        assert_eq!(take_output().map(read), Some(ProgramResumeAction::Clear));
        assert!(!pending());

        set(resume.clone());
        assert_eq!(
            take_output().map(read),
            Some(ProgramResumeAction::Set(resume.clone()))
        );
        set(resume.clone());
        assert!(!pending(), "an unchanged command is not reported again");
        host_forgot();
        assert_eq!(
            take_output().map(read),
            Some(ProgramResumeAction::Set(resume.clone()))
        );
        set(ProgramResume::new(["app", "bad\u{7}"]));
        assert_eq!(take_output().map(read), Some(ProgramResumeAction::Clear));
        host_forgot();
        assert!(
            !pending(),
            "nothing to withdraw after a handoff when nothing is wanted"
        );

        reset_for_test(None);
        set(resume);
        assert!(!pending());
        assert_eq!(take_output(), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_795_543_200;

    fn token() -> ProgramResumeToken {
        ProgramResumeToken::parse("dummy-token-replace-me").unwrap()
    }

    fn b64(text: &str) -> String {
        STANDARD.encode(text)
    }

    /// A body signed with the test token, as a program holding it would write it.
    fn signed(body: &str) -> Vec<u8> {
        let sequence = seal(body.as_bytes(), &token());
        sequence[PREFIX.len()..sequence.len() - TERMINATOR.len()].to_vec()
    }

    fn verify(body: &[u8]) -> ProgramResumeVerdict {
        verify_report(body, &token(), NOW, PathStyle::Posix)
    }

    fn rejected(body: &str) -> Option<ProgramResumeRejection> {
        match verify(&signed(body)) {
            ProgramResumeVerdict::Rejected { reason, .. } => Some(reason),
            _ => None,
        }
    }

    /// The `mac` values the specification publishes for its examples.
    #[test]
    fn macs_match_the_specification_examples() {
        let nvim = format!(
            "pid=74877:time={NOW}:argv={},{},{}",
            b64("nvim"),
            b64("-S"),
            b64("/home/user/.local/state/nvim/sessions/8f2c1d.vim"),
        );
        let lazygit = format!(
            "pid=74877:time={NOW}:argv={}:cwd={}",
            b64("lazygit"),
            b64("/home/user/src/project"),
        );
        let wrapper = format!(
            "pid=90412:time={NOW}:argv={},{},{}",
            b64("resume-wrap"),
            b64("ssh"),
            b64("devbox"),
        );
        let cases = [
            (
                nvim.as_str(),
                "9dbb99bfb856749a87563839d7ce9062818d78cf25909db93f309e0cd3b1909b",
            ),
            (
                "pid=74877:time=1795543200:clear=1",
                "c30603369f98fef581a4098be889175b0c74f0641e49f8b25f4326cb38f97c93",
            ),
            (
                lazygit.as_str(),
                "35cb909805c380336efd3689a125acc774a9dec8422a1d21492ebec06ca758e1",
            ),
            (
                wrapper.as_str(),
                "e76149d0ba54a83570ffab0583867dacdfa23928ba9d18604f0badea88b62b65",
            ),
        ];
        for (body, mac) in cases {
            assert_eq!(
                std::str::from_utf8(&token().mac(body.as_bytes())).unwrap(),
                mac,
                "{body}"
            );
        }
    }

    #[test]
    fn an_encoded_report_verifies_with_its_arguments_intact() {
        let cwd = match PathStyle::HOST {
            PathStyle::Posix => "/home/user/src/project",
            PathStyle::Windows => r"C:\Users\user\src\project",
        };
        let resume = ProgramResume::new(["lazygit", "$(reboot)", "a; b", "", "ünï"]).cwd(cwd);
        let verify_host = |body: &[u8]| verify_report(body, &token(), NOW, PathStyle::HOST);
        let sequence = encode_report(&resume, 4242, NOW, &token()).unwrap();
        let body = &sequence[PREFIX.len()..sequence.len() - TERMINATOR.len()];
        assert_eq!(
            verify_host(body),
            ProgramResumeVerdict::Verified(VerifiedProgramResume {
                pid: 4242,
                time: NOW,
                action: ProgramResumeAction::Set(resume),
            })
        );
        let clear = encode_clear(4242, NOW, &token());
        let body = &clear[PREFIX.len()..clear.len() - TERMINATOR.len()];
        assert!(matches!(
            verify_host(body),
            ProgramResumeVerdict::Verified(VerifiedProgramResume {
                action: ProgramResumeAction::Clear,
                ..
            })
        ));
    }

    /// The specification's invalid-report table: these must change nothing.
    #[test]
    fn unauthenticated_or_stale_reports_are_ignored() {
        let good = format!("pid=1:time={NOW}:argv={}", b64("lazygit"));
        let mut wrong_mac = good.clone().into_bytes();
        wrong_mac.extend_from_slice(format!(":mac={}", "0".repeat(64)).as_bytes());
        let mut mac_not_last = signed(&good);
        mac_not_last.extend_from_slice(b":cwd=Lw==");
        let stale = signed(&format!("pid=1:time={}:clear=1", NOW - 61));
        let future = signed(&format!("pid=1:time={}:clear=1", NOW + 61));
        let untimed = signed("pid=1:clear=1");
        let huge_time = signed("pid=1:time=99999999999999999999999:clear=1");
        let other_token = {
            let other = ProgramResumeToken::parse("another-token-entirely").unwrap();
            let sequence = seal(good.as_bytes(), &other);
            sequence[PREFIX.len()..sequence.len() - TERMINATOR.len()].to_vec()
        };
        for body in [
            wrong_mac,
            good.clone().into_bytes(),
            mac_not_last,
            stale,
            future,
            untimed,
            huge_time,
            other_token,
            b"?".to_vec(),
        ] {
            assert_eq!(
                verify(&body),
                ProgramResumeVerdict::Ignored,
                "{}",
                String::from_utf8_lossy(&body)
            );
        }
        assert!(matches!(
            verify(&signed(&format!("pid=1:time={}:clear=1", NOW - 60))),
            ProgramResumeVerdict::Verified(_)
        ));
    }

    #[test]
    fn authentic_reports_that_break_a_rule_are_rejected_for_their_owner() {
        use ProgramResumeRejection::*;
        let lazygit = b64("lazygit");
        let cases = [
            (format!("argv={}", b64("./run.sh")), InvalidProgram),
            (format!("argv={}", b64("-rf")), InvalidProgram),
            (format!("argv={lazygit}:clear=1"), MissingKey),
            (
                format!("argv={lazygit}:cwd={}", b64("project")),
                RelativeCwd,
            ),
            (format!("argv={lazygit}:need=resume"), UnimplementedNeed),
            ("argv=".to_string(), InvalidProgram),
            (format!("argv={lazygit},{}", b64("a\nb")), InvalidText),
            (format!("argv={lazygit},bm9=="), InvalidText),
            (format!("argv={lazygit}:argv={lazygit}"), RepeatedKey),
            (format!("argv={lazygit}:Bad=1"), Malformed),
            (format!("argv={lazygit}:cwd=a b"), Malformed),
            ("clear=2".to_string(), InvalidValue),
            (
                format!("argv={}", vec![lazygit.as_str(); 257].join(",")),
                TooManyArguments,
            ),
        ];
        for (fields, reason) in cases {
            let body = format!("pid=7:time={NOW}:{fields}");
            assert_eq!(
                verify(&signed(&body)),
                ProgramResumeVerdict::Rejected {
                    pid: Some(7),
                    reason
                },
                "{body}"
            );
        }
        // An owner that cannot be represented owns nothing, so nothing is removed for it.
        assert_eq!(
            verify(&signed(&format!("pid=4294967296:time={NOW}:clear=1"))),
            ProgramResumeVerdict::Rejected {
                pid: None,
                reason: InvalidValue
            }
        );
    }

    #[test]
    fn unknown_keys_are_ignored_and_padding_is_optional_but_exact() {
        let report = format!(
            "pid=7:time={NOW}:argv=bmFubw,{}:future=x:need=cwd,clear",
            b64("ok")
        );
        assert!(matches!(
            verify(&signed(&report)),
            ProgramResumeVerdict::Verified(VerifiedProgramResume {
                action: ProgramResumeAction::Set(ref resume),
                ..
            }) if resume.argv() == ["nano", "ok"]
        ));
        assert_eq!(
            rejected(&format!("pid=7:time={NOW}:argv=bmFubw=")),
            Some(ProgramResumeRejection::InvalidText)
        );
        // 256 arguments is this terminal's limit, and a report at it is accepted.
        let at_limit = vec![b64("x"); MAX_ARGV].join(",");
        assert_eq!(rejected(&format!("pid=7:time={NOW}:argv={at_limit}")), None);
    }

    /// Revision 0.6's Windows rules, checked on every platform.
    #[test]
    fn windows_paths_follow_revision_0_6() {
        let windows = PathStyle::Windows;
        for path in [
            r"C:\Users\me\code",
            "C:/Users/me/code",
            r"\\server\share\code",
        ] {
            assert!(windows.is_absolute(path), "{path}");
        }
        for path in [r"\code", "/code", "C:code", "/C:/Users/me/code", "code"] {
            assert!(!windows.is_absolute(path), "{path}");
        }
        assert!(windows.is_bare_command("lazygit.exe"));
        for name in [r"bin\lazygit", "bin/lazygit", "C:lazygit", "-x", ""] {
            assert!(!windows.is_bare_command(name), "{name}");
        }
        assert!(PathStyle::Posix.is_bare_command(r"odd\name"));
        assert!(!PathStyle::Posix.is_absolute(r"C:\code"));
    }

    #[test]
    fn a_report_beyond_what_every_terminal_accepts_is_not_encoded() {
        let many = ProgramResume::new(std::iter::repeat_n("x", PORTABLE_ARGV + 1));
        assert_eq!(
            encode_report(&many, 1, NOW, &token()),
            Err(ProgramResumeError::TooLarge)
        );
        let long = ProgramResume::new(["x".to_string(), "y".repeat(PORTABLE_SEQUENCE_BYTES)]);
        assert_eq!(
            encode_report(&long, 1, NOW, &token()),
            Err(ProgramResumeError::TooLarge)
        );
        assert_eq!(
            encode_report(&ProgramResume::new(["a\u{7}"]), 1, NOW, &token()),
            Err(ProgramResumeError::ControlCharacter)
        );
    }

    #[test]
    fn tokens_are_validated_and_never_printed() {
        assert!(ProgramResumeToken::parse("short").is_none());
        assert!(ProgramResumeToken::parse("has space in it, twenty two+").is_none());
        assert!(ProgramResumeToken::parse(&"a".repeat(65)).is_none());
        assert_eq!(format!("{:?}", token()), "ProgramResumeToken(..)");
    }

    #[cfg(feature = "terminal-core")]
    #[test]
    fn generated_tokens_are_valid_and_distinct() {
        let a = ProgramResumeToken::generate().unwrap();
        let b = ProgramResumeToken::generate().unwrap();
        assert!(ProgramResumeToken::parse(a.expose()).is_some());
        assert_ne!(a, b);
    }
}
