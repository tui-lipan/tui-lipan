//! Byte-exact terminal output baselines across core UI flows.
//!
//! Runs small, self-contained fixtures in a fixed-size PTY (80x24, 8x16 px cells)
//! under a controlled environment, answers synchronous startup probes with a
//! deterministic fake terminal, drives scripted input by synchronizing on
//! synchronized-output frame boundaries (`\x1b[?2026l`) instead of sleeps, and
//! compares the raw byte stream against committed goldens in
//! `tests/byte-baselines/`.
//!
//! # Updating goldens or comparing two builds
//!
//! Record committed goldens from the current build:
//! ```sh
//! TUI_LIPAN_UPDATE_BYTE_BASELINES=1 cargo test --features terminal-images --test terminal_byte_baseline
//! ```
//!
//! Compare two builds using a scratch directory under `target/`:
//! ```sh
//! TUI_LIPAN_UPDATE_BYTE_BASELINES=1 TUI_LIPAN_BYTE_BASELINE_DIR=target/byte-base-a \
//!     cargo test --features terminal-images --test terminal_byte_baseline
//! # switch commit / rebuild
//! TUI_LIPAN_BYTE_BASELINE_DIR=target/byte-base-a \
//!     cargo test --features terminal-images --test terminal_byte_baseline
//! ```
#![cfg(all(target_os = "linux", feature = "terminal-images"))]

use std::ffi::CStr;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use tui_lipan::prelude::*;

const FIXTURE_ENV: &str = "TUI_LIPAN_BYTE_BASELINE_FIXTURE";
const BASELINE_DIR_ENV: &str = "TUI_LIPAN_BYTE_BASELINE_DIR";
const UPDATE_ENV: &str = "TUI_LIPAN_UPDATE_BYTE_BASELINES";
const DEFAULT_BASELINE_DIR: &str = "tests/byte-baselines";
const ACTUAL_DUMP_DIR: &str = "target/byte-baseline-actual";

const FRAME_END: &[u8] = b"\x1b[?2026l";
const PTY_COLS: u16 = 80;
const PTY_ROWS: u16 = 24;
const CELL_PX_W: u16 = 8;
const CELL_PX_H: u16 = 16;

#[derive(Clone, Copy)]
enum WaitCondition {
    /// Wait for the next synchronized frame end after the previous step.
    FrameEnd,
    /// Wait until `marker` appears after the previous step, then wait for the
    /// synchronized frame end that closes that frame.
    MarkerThenFrameEnd(&'static [u8]),
}

#[derive(Clone, Copy)]
struct Step {
    wait: WaitCondition,
    send: &'static [u8],
}

#[derive(Clone, Copy, Default)]
struct HarnessConfig {
    kitty_graphics: bool,
}

// ─── Tests ───────────────────────────────────────────────────────────────────

#[test]
fn baseline_list() {
    run_or_verify(
        "list",
        "baseline_list",
        HarnessConfig::default(),
        &[
            Step {
                wait: WaitCondition::FrameEnd,
                send: b"\x1b[B", // Down
            },
            Step {
                wait: WaitCondition::FrameEnd,
                send: b"\x1b[B", // Down
            },
            Step {
                wait: WaitCondition::FrameEnd,
                send: b"\x1b[A", // Up
            },
            Step {
                wait: WaitCondition::FrameEnd,
                send: b"q",
            },
        ],
        fixture_list,
    );
}

#[test]
fn baseline_text_editing() {
    run_or_verify(
        "text_editing",
        "baseline_text_editing",
        HarnessConfig::default(),
        &[
            Step {
                wait: WaitCondition::FrameEnd,
                send: b"h",
            },
            Step {
                wait: WaitCondition::FrameEnd,
                send: b"i",
            },
            Step {
                wait: WaitCondition::FrameEnd,
                send: b"\x7f", // Backspace
            },
            Step {
                wait: WaitCondition::FrameEnd,
                send: b"o",
            },
            Step {
                wait: WaitCondition::FrameEnd,
                send: b"\t", // Focus TextArea
            },
            Step {
                wait: WaitCondition::FrameEnd,
                send: b"a",
            },
            Step {
                wait: WaitCondition::FrameEnd,
                send: b"\r", // Newline in TextArea
            },
            Step {
                wait: WaitCondition::FrameEnd,
                send: b"b",
            },
            Step {
                wait: WaitCondition::FrameEnd,
                send: b"\x11", // Ctrl+Q
            },
        ],
        fixture_text_editing,
    );
}

#[test]
fn baseline_overlays() {
    run_or_verify(
        "overlays",
        "baseline_overlays",
        HarnessConfig::default(),
        &[
            Step {
                wait: WaitCondition::FrameEnd,
                send: b"m", // Open modal
            },
            Step {
                wait: WaitCondition::FrameEnd,
                send: b"c", // Close modal
            },
            Step {
                wait: WaitCondition::FrameEnd,
                send: b"q",
            },
        ],
        fixture_overlays,
    );
}

#[test]
fn baseline_scroll() {
    run_or_verify(
        "scroll",
        "baseline_scroll",
        HarnessConfig::default(),
        &[
            Step {
                wait: WaitCondition::FrameEnd,
                send: b"\x1b[B", // Down
            },
            Step {
                wait: WaitCondition::FrameEnd,
                send: b"\x1b[6~", // PageDown
            },
            Step {
                wait: WaitCondition::FrameEnd,
                send: b"\x1b[A", // Up
            },
            Step {
                wait: WaitCondition::FrameEnd,
                send: b"q",
            },
        ],
        fixture_scroll,
    );
}

#[test]
fn baseline_inline_mode() {
    run_or_verify(
        "inline_mode",
        "baseline_inline_mode",
        HarnessConfig::default(),
        &[
            Step {
                wait: WaitCondition::FrameEnd,
                send: b"a", // Add item
            },
            Step {
                wait: WaitCondition::FrameEnd,
                send: b"a", // Add second item
            },
            Step {
                wait: WaitCondition::FrameEnd,
                send: b"x", // Toggle details
            },
            Step {
                wait: WaitCondition::FrameEnd,
                send: b"q", // Quit with exit_view
            },
        ],
        fixture_inline_mode,
    );
}

#[test]
fn baseline_terminal_pane() {
    run_or_verify(
        "terminal_pane",
        "baseline_terminal_pane",
        HarnessConfig::default(),
        &[
            Step {
                wait: WaitCondition::FrameEnd,
                send: b"t", // Highlight query "t"
            },
            Step {
                wait: WaitCondition::FrameEnd,
                send: b"e", // Highlight query "te"
            },
            Step {
                wait: WaitCondition::FrameEnd,
                send: b"x", // Clear query
            },
            Step {
                wait: WaitCondition::FrameEnd,
                send: b"q",
            },
        ],
        fixture_terminal_pane,
    );
}

#[test]
fn baseline_images_kitty_on() {
    // Wait for the Kitty Unicode placeholder emitted once the async encoder
    // finishes frame 1's request and paints the image on frame 2.
    const KITTY_PLACEHOLDER_UTF8: &[u8] = "\u{10eeee}".as_bytes();
    run_or_verify(
        "images_kitty_on",
        "baseline_images_kitty_on",
        HarnessConfig {
            kitty_graphics: true,
        },
        &[
            Step {
                wait: WaitCondition::MarkerThenFrameEnd(KITTY_PLACEHOLDER_UTF8),
                send: b"m", // Open modal over image
            },
            Step {
                wait: WaitCondition::MarkerThenFrameEnd(b"Modal over image"),
                send: b"c", // Close modal
            },
            Step {
                wait: WaitCondition::FrameEnd,
                send: b"q",
            },
        ],
        fixture_images,
    );
}

#[test]
fn baseline_images_kitty_off() {
    // ratatui-image halfblocks draw with U+2584 LOWER HALF BLOCK.
    const HALFBLOCK_UTF8: &[u8] = "▄".as_bytes();
    run_or_verify(
        "images_kitty_off",
        "baseline_images_kitty_off",
        HarnessConfig {
            kitty_graphics: false,
        },
        &[
            Step {
                wait: WaitCondition::MarkerThenFrameEnd(HALFBLOCK_UTF8),
                send: b"m", // Open modal over image
            },
            Step {
                wait: WaitCondition::MarkerThenFrameEnd(b"Modal over image"),
                send: b"c", // Close modal
            },
            Step {
                wait: WaitCondition::FrameEnd,
                send: b"q",
            },
        ],
        fixture_images,
    );
}

// ─── Harness ─────────────────────────────────────────────────────────────────

fn run_or_verify(
    name: &str,
    test_fn_name: &str,
    config: HarnessConfig,
    steps: &[Step],
    fixture: fn(),
) {
    if std::env::var(FIXTURE_ENV).as_deref() == Ok(name) {
        fixture();
        // Exit before libtest prints its wall-clock summary (`finished in 0.0Xs`)
        // so the captured PTY byte stream contains no test-harness timing noise.
        let _ = std::io::stdout().flush();
        std::process::exit(0);
    }

    let captured = capture_fixture_bytes(name, test_fn_name, config, steps);
    assert!(
        !captured.is_empty(),
        "fixture `{name}` produced zero terminal bytes"
    );

    let baseline_dir = baseline_dir();
    let golden_path = baseline_dir.join(format!("{name}.bin"));

    if update_mode() {
        fs::create_dir_all(&baseline_dir)
            .unwrap_or_else(|err| panic!("create {}: {err}", baseline_dir.display()));
        fs::write(&golden_path, &captured)
            .unwrap_or_else(|err| panic!("write {}: {err}", golden_path.display()));
        return;
    }

    let expected = fs::read(&golden_path).unwrap_or_else(|err| {
        panic!(
            "missing byte baseline {}: {err}\n\
             Record goldens with:\n  \
             {UPDATE_ENV}=1 cargo test --features terminal-images --test terminal_byte_baseline",
            golden_path.display()
        )
    });

    if captured != expected {
        let actual_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(ACTUAL_DUMP_DIR);
        let _ = fs::create_dir_all(&actual_dir);
        let actual_path = actual_dir.join(format!("{name}.bin"));
        let _ = fs::write(&actual_path, &captured);

        let diff = describe_byte_diff(&expected, &captured);
        panic!(
            "terminal byte baseline mismatch for `{name}`\n\
             golden: {} ({} bytes)\n\
             actual: {} ({} bytes)\n\
             {diff}",
            golden_path.display(),
            expected.len(),
            actual_path.display(),
            captured.len(),
        );
    }
}

fn baseline_dir() -> PathBuf {
    if let Ok(dir) = std::env::var(BASELINE_DIR_ENV) {
        let path = PathBuf::from(dir);
        if path.is_absolute() {
            return path;
        }
        return PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(path);
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(DEFAULT_BASELINE_DIR)
}

fn update_mode() -> bool {
    matches!(
        std::env::var(UPDATE_ENV).as_deref(),
        Ok("1" | "true" | "TRUE" | "yes")
    )
}

fn capture_fixture_bytes(
    name: &str,
    test_fn_name: &str,
    config: HarnessConfig,
    steps: &[Step],
) -> Vec<u8> {
    let (master, slave) = open_pty(PTY_COLS, PTY_ROWS, CELL_PX_W, CELL_PX_H);

    let mut command = Command::new(std::env::current_exe().expect("test binary path"));
    command
        .args([test_fn_name, "--exact", "--nocapture", "--test-threads=1"])
        .env_clear()
        .env(FIXTURE_ENV, name)
        .env("TERM", "xterm-256color")
        .env("COLORTERM", "truecolor")
        .env("LANG", "C.UTF-8")
        .env("LC_ALL", "C.UTF-8")
        .env("HOME", "/nonexistent")
        .env("XDG_CONFIG_HOME", "/nonexistent")
        .env("TUI_LIPAN_GRAPHICS_SHM", "0")
        .env("TUI_LIPAN_IMAGE_ENCODE_WORKERS", "1")
        .stdin(Stdio::from(slave.try_clone().expect("dup slave")))
        .stdout(Stdio::from(slave.try_clone().expect("dup slave")))
        .stderr(Stdio::from(slave));

    // SAFETY: only async-signal-safe syscalls between fork and exec.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }

    let mut child = command.spawn().expect("spawn fixture child");
    // Drop the slave fds held by the parent so the master reads EOF when the child exits.
    drop(command);

    let mut master_file = File::from(master);
    let recorded = drive_pty(&mut master_file, &mut child, name, config, steps);

    let status = child.wait().expect("wait for fixture child");
    assert!(
        status.success(),
        "fixture `{name}` exited unsuccessfully: {status}\noutput:\n{}",
        escape_bytes(&recorded)
    );

    recorded
}

fn drive_pty(
    terminal: &mut File,
    child: &mut std::process::Child,
    name: &str,
    config: HarnessConfig,
    steps: &[Step],
) -> Vec<u8> {
    let mut recorded = Vec::with_capacity(16 * 1024);
    let mut query_scan_pos = 0usize;
    let mut step_index = 0usize;
    let mut step_cursor = 0usize;
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut buf = [0u8; 8192];

    loop {
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!(
                "fixture `{name}` timed out at step {step_index}/{} ({} bytes recorded)\n\
                 tail:\n{}",
                steps.len(),
                recorded.len(),
                escape_bytes(&recorded[recorded.len().saturating_sub(512)..])
            );
        }

        let mut pfd = libc::pollfd {
            fd: terminal.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: valid fd, single pollfd.
        let ready = unsafe { libc::poll(&mut pfd, 1, 50) };
        if ready < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            panic!("poll failed for `{name}`: {err}");
        }
        if ready == 0 {
            continue;
        }

        match terminal.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                recorded.extend_from_slice(&buf[..n]);
                answer_queries(terminal, &recorded, &mut query_scan_pos, config);

                while step_index < steps.len() {
                    let step = steps[step_index];
                    let Some(next_cursor) = check_wait(&recorded, step_cursor, step.wait) else {
                        break;
                    };
                    terminal
                        .write_all(step.send)
                        .unwrap_or_else(|err| panic!("write step {step_index} to `{name}`: {err}"));
                    step_cursor = next_cursor;
                    step_index += 1;
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            // On Linux, reading from a PTY master after the slave closes returns EIO.
            Err(err) if err.raw_os_error() == Some(libc::EIO) => break,
            Err(err) => panic!("read from PTY for `{name}` failed: {err}"),
        }
    }

    assert_eq!(
        step_index,
        steps.len(),
        "fixture `{name}` exited early at step {step_index}/{} ({} bytes)\ntail:\n{}",
        steps.len(),
        recorded.len(),
        escape_bytes(&recorded[recorded.len().saturating_sub(512)..])
    );

    recorded
}

fn check_wait(recorded: &[u8], from: usize, cond: WaitCondition) -> Option<usize> {
    match cond {
        WaitCondition::FrameEnd => {
            find_bytes(recorded, FRAME_END, from).map(|i| i + FRAME_END.len())
        }
        WaitCondition::MarkerThenFrameEnd(marker) => {
            let marker_pos = find_bytes(recorded, marker, from)?;
            let frame_end_pos = find_bytes(recorded, FRAME_END, marker_pos + marker.len())?;
            Some(frame_end_pos + FRAME_END.len())
        }
    }
}

/// Answer synchronous startup/teardown terminal queries in wire order.
///
/// Leaves `scan_pos` at any incomplete escape sequence at the tail of `recorded`
/// so queries split across `read()` calls are never skipped.
fn answer_queries(
    terminal: &mut File,
    recorded: &[u8],
    scan_pos: &mut usize,
    config: HarnessConfig,
) {
    const QUERIES: &[(&[u8], &[u8])] = &[
        (b"\x1b[6n", b"\x1b[1;1R"),
        (b"\x1b[5n", b"\x1b[0n"),
        (b"\x1b[c", b"\x1b[?62;22c"),
        (b"\x1b[?u", b"\x1b[?0u"),
        (b"\x1b[?1016$p", b"\x1b[?1016;2$y"),
        (b"\x1b[16t", b"\x1b[6;16;8t"),
        (b"\x1bP$q q\x1b\\", b"\x1bP1$r2 q\x1b\\"),
    ];
    const KITTY_QUERY_PREFIX: &[u8] = b"\x1b_Gi=31,";

    let mut i = *scan_pos;
    while i < recorded.len() {
        if recorded[i] != 0x1b {
            i += 1;
            continue;
        }

        let tail = &recorded[i..];

        // Check Kitty graphics probe (`\x1b_Gi=31,...\x1b\\`).
        if tail.starts_with(KITTY_QUERY_PREFIX) {
            if let Some(st) = find_bytes(tail, b"\x1b\\", KITTY_QUERY_PREFIX.len()) {
                if config.kitty_graphics {
                    let _ = terminal.write_all(b"\x1b_Gi=31;OK\x1b\\");
                }
                i += st + 2;
                continue;
            }
            // Incomplete Kitty APC: wait for more bytes.
            break;
        }

        let mut matched = false;
        let mut maybe_prefix = KITTY_QUERY_PREFIX.starts_with(tail);
        for &(query, reply) in QUERIES {
            if tail.starts_with(query) {
                let _ = terminal.write_all(reply);
                i += query.len();
                matched = true;
                break;
            }
            if query.starts_with(tail) {
                maybe_prefix = true;
            }
        }
        if matched {
            continue;
        }
        if maybe_prefix {
            // Tail could be the start of a query split across reads.
            break;
        }
        i += 1;
    }

    *scan_pos = i;
}

fn open_pty(cols: u16, rows: u16, cell_px_w: u16, cell_px_h: u16) -> (OwnedFd, File) {
    // SAFETY: standard POSIX PTY setup with checked return values.
    unsafe {
        let master = libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC);
        assert!(master >= 0, "posix_openpt failed");
        let master = OwnedFd::from_raw_fd(master);
        assert_eq!(libc::grantpt(master.as_raw_fd()), 0, "grantpt failed");
        assert_eq!(libc::unlockpt(master.as_raw_fd()), 0, "unlockpt failed");
        let mut name = [0 as libc::c_char; 128];
        assert_eq!(
            libc::ptsname_r(master.as_raw_fd(), name.as_mut_ptr(), name.len()),
            0,
            "ptsname_r failed"
        );
        let path = CStr::from_ptr(name.as_ptr()).to_string_lossy().into_owned();
        let winsize = libc::winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: cols.saturating_mul(cell_px_w),
            ws_ypixel: rows.saturating_mul(cell_px_h),
        };
        assert_eq!(
            libc::ioctl(master.as_raw_fd(), libc::TIOCSWINSZ, &winsize),
            0,
            "TIOCSWINSZ failed"
        );
        let slave = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NOCTTY)
            .open(Path::new(&path))
            .expect("open PTY slave");
        (master, slave)
    }
}

fn find_bytes(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() {
        return Some(from.min(haystack.len()));
    }
    haystack
        .get(from..)?
        .windows(needle.len())
        .position(|window| window == needle)
        .map(|pos| pos + from)
}

fn describe_byte_diff(expected: &[u8], actual: &[u8]) -> String {
    let first_diff = expected
        .iter()
        .zip(actual.iter())
        .position(|(a, b)| a != b)
        .unwrap_or_else(|| expected.len().min(actual.len()));
    let ctx_start = first_diff.saturating_sub(32);
    let exp_end = (first_diff + 64).min(expected.len());
    let act_end = (first_diff + 64).min(actual.len());
    format!(
        "first difference at byte offset {first_diff}:\n  expected[{}..{}]: {}\n  actual  [{}..{}]: {}",
        ctx_start,
        exp_end,
        escape_bytes(&expected[ctx_start..exp_end]),
        ctx_start,
        act_end,
        escape_bytes(&actual[ctx_start..act_end]),
    )
}

fn escape_bytes(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        match b {
            0x1b => out.push_str("\\x1b"),
            b'\r' => out.push_str("\\r"),
            b'\n' => out.push_str("\\n"),
            b'\t' => out.push_str("\\t"),
            b'\\' => out.push_str("\\\\"),
            0x20..=0x7e => out.push(char::from(b)),
            _ => {
                use std::fmt::Write as _;
                let _ = write!(out, "\\x{b:02x}");
            }
        }
    }
    out
}

// ─── Fixtures ────────────────────────────────────────────────────────────────

fn fixture_list() {
    struct ListFixture;

    #[derive(Default)]
    struct State {
        selected: usize,
    }

    #[derive(Clone)]
    enum Msg {
        Select(usize),
    }

    const ITEMS: &[&str] = &[
        "Overview",
        "Workspaces",
        "Deployments",
        "Metrics",
        "Alerts",
        "Settings",
    ];

    impl Component for ListFixture {
        type Message = Msg;
        type Properties = ();
        type State = State;

        fn create_state(&self, _props: &Self::Properties) -> Self::State {
            State::default()
        }

        fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
            match msg {
                Msg::Select(index) => ctx.state.selected = index,
            }
            Update::render()
        }

        fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
            if key.code == KeyCode::Char('q') {
                ctx.quit();
                return KeyUpdate::handled(Update::none());
            }
            KeyUpdate::unhandled(Update::none())
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            Frame::new()
                .title("Navigation")
                .border(true)
                .border_style(BorderStyle::Rounded)
                .footer_left(format!("Selected: {}", ITEMS[ctx.state.selected]))
                .child(
                    List::new()
                        .items(ITEMS.iter().copied().map(ListItem::new))
                        .selected(ctx.state.selected)
                        .on_select(ctx.link().callback(|ev: ListEvent| Msg::Select(ev.index)))
                        .key("nav-list"),
                )
                .into()
        }
    }

    App::new()
        .focus_policy(FocusPolicy::Auto)
        .mouse(true)
        .mount(ListFixture)
        .run()
        .expect("list fixture run");
}

fn fixture_text_editing() {
    struct TextEditingFixture;

    #[derive(Default)]
    struct State {
        input: TextInput,
        editor: TextEditor,
    }

    #[derive(Clone)]
    enum Msg {
        InputChanged(InputEvent),
        EditorChanged(TextAreaEvent),
    }

    impl Component for TextEditingFixture {
        type Message = Msg;
        type Properties = ();
        type State = State;

        fn create_state(&self, _props: &Self::Properties) -> Self::State {
            State::default()
        }

        fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
            match msg {
                Msg::InputChanged(ev) => {
                    ctx.state.input.set_text(ev.value.as_ref());
                    ctx.state.input.set_cursor_keep_anchor(ev.cursor);
                    ctx.state.input.set_anchor(ev.anchor);
                }
                Msg::EditorChanged(ev) => {
                    ctx.state.editor.set_text(ev.value.as_ref());
                    ctx.state.editor.set_cursor_keep_anchor(ev.cursor);
                    ctx.state.editor.set_anchor(ev.anchor);
                }
            }
            Update::render()
        }

        fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
            if key.mods.ctrl && matches!(key.code, KeyCode::Char('q') | KeyCode::Char('Q')) {
                ctx.quit();
                return KeyUpdate::handled(Update::none());
            }
            KeyUpdate::unhandled(Update::none())
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            Frame::new()
                .title("Text Editing")
                .border(true)
                .padding(1)
                .child(
                    VStack::new()
                        .gap(1)
                        .child(
                            Input::new(ctx.state.input.text().to_string())
                                .cursor(ctx.state.input.cursor())
                                .anchor(ctx.state.input.anchor())
                                .placeholder("Subject")
                                .caret_blinking(false)
                                .on_change(ctx.link().callback(Msg::InputChanged))
                                .key("subject"),
                        )
                        .child(
                            TextArea::new(ctx.state.editor.text().to_string())
                                .cursor(ctx.state.editor.cursor())
                                .anchor(ctx.state.editor.anchor())
                                .line_numbers(true)
                                .caret_blinking(false)
                                .on_change(ctx.link().callback(Msg::EditorChanged))
                                .key("body"),
                        ),
                )
                .into()
        }
    }

    App::new()
        .focus_policy(FocusPolicy::Auto)
        .mouse(true)
        .mount(TextEditingFixture)
        .run()
        .expect("text editing fixture run");
}

fn fixture_overlays() {
    struct OverlaysFixture;

    #[derive(Default)]
    struct State {
        modal_open: bool,
    }

    impl Component for OverlaysFixture {
        type Message = ();
        type Properties = ();
        type State = State;

        fn create_state(&self, _props: &Self::Properties) -> Self::State {
            State::default()
        }

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
            match key.code {
                KeyCode::Char('m') => {
                    ctx.state.modal_open = true;
                    KeyUpdate::handled(Update::render())
                }
                KeyCode::Char('c') if ctx.state.modal_open => {
                    ctx.state.modal_open = false;
                    KeyUpdate::handled(Update::render())
                }
                KeyCode::Char('q') => {
                    ctx.quit();
                    KeyUpdate::handled(Update::none())
                }
                _ => KeyUpdate::unhandled(Update::none()),
            }
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            let mut root = ZStack::new().child(
                Frame::new()
                    .title("Workspace")
                    .border(true)
                    .padding(1)
                    .child(
                        VStack::new()
                            .gap(1)
                            .child(Text::new("Primary panel behind overlay backdrop."))
                            .child(Text::new(
                                "Press m to open modal, Esc to dismiss, q to quit.",
                            )),
                    ),
            );

            if ctx.state.modal_open {
                root = root.child(
                    Modal::new()
                        .title("Confirm Action")
                        .width(Length::Px(36))
                        .height(Length::Auto)
                        .border_style(BorderStyle::Rounded)
                        .backdrop_style(Style::new().dim())
                        .child(
                            VStack::new()
                                .gap(1)
                                .child(Text::new("Apply pending configuration changes?"))
                                .child(
                                    HStack::new()
                                        .gap(2)
                                        .child(Button::new("Cancel").key("cancel"))
                                        .child(Button::filled("Apply").key("apply")),
                                ),
                        )
                        .key("confirm-modal"),
                );
            }

            root.into()
        }
    }

    App::new()
        .mouse(true)
        .mount(OverlaysFixture)
        .run()
        .expect("overlays fixture run");
}

fn fixture_scroll() {
    struct ScrollFixture;

    #[derive(Default)]
    struct State {
        offset: usize,
    }

    #[derive(Clone)]
    enum Msg {
        Scrolled(usize),
    }

    impl Component for ScrollFixture {
        type Message = Msg;
        type Properties = ();
        type State = State;

        fn create_state(&self, _props: &Self::Properties) -> Self::State {
            State::default()
        }

        fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
            match msg {
                Msg::Scrolled(offset) => ctx.state.offset = offset,
            }
            Update::render()
        }

        fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
            if key.code == KeyCode::Char('q') {
                ctx.quit();
                return KeyUpdate::handled(Update::none());
            }
            KeyUpdate::unhandled(Update::none())
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            let mut scroll = ScrollView::new()
                .scrollbar(true)
                .scroll_keys(ScrollKeymap::DEFAULT)
                .offset(ctx.state.offset)
                .on_scroll(
                    ctx.link()
                        .callback(|ev: ScrollEvent| Msg::Scrolled(ev.offset)),
                );
            for i in 1..=36 {
                scroll = scroll.child(Text::new(format!("Line {i:02}: deterministic scroll row")));
            }
            Frame::new()
                .title("Scrollable Log")
                .border(true)
                .footer_left(format!("offset={}", ctx.state.offset))
                .child(scroll.key("log-scroll"))
                .into()
        }
    }

    App::new()
        .focus_policy(FocusPolicy::Auto)
        .mouse(true)
        .mount(ScrollFixture)
        .run()
        .expect("scroll fixture run");
}

fn fixture_inline_mode() {
    struct InlineFixture;

    struct State {
        items: Vec<String>,
        details: bool,
    }

    impl Component for InlineFixture {
        type Message = ();
        type Properties = ();
        type State = State;

        fn create_state(&self, _props: &Self::Properties) -> Self::State {
            State {
                items: vec!["step 1: initialized".to_string()],
                details: false,
            }
        }

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
            match key.code {
                KeyCode::Char('a') => {
                    let next = ctx.state.items.len() + 1;
                    ctx.state.items.push(format!("step {next}: ready"));
                    KeyUpdate::handled(Update::render())
                }
                KeyCode::Char('x') => {
                    ctx.state.details = !ctx.state.details;
                    KeyUpdate::handled(Update::render())
                }
                KeyCode::Char('q') => {
                    ctx.quit();
                    KeyUpdate::handled(Update::none())
                }
                _ => KeyUpdate::unhandled(Update::none()),
            }
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            let mut stack = VStack::new()
                .child(Text::new("Inline baseline fixture"))
                .child(Text::new(format!("Items: {}", ctx.state.items.len())));
            for item in &ctx.state.items {
                stack = stack.child(Text::new(format!("  - {item}")));
            }
            if ctx.state.details {
                stack = stack.child(Text::new("Details expanded cleanly."));
            }
            stack.into()
        }
    }

    App::new()
        .inline_ephemeral(InlineHeight::auto_capped(10))
        .mount(InlineFixture)
        .exit_view(|_component, ctx| {
            Text::new(format!("Inline finished ({} items)", ctx.state.items.len())).into()
        })
        .run()
        .expect("inline fixture run");
}

fn fixture_terminal_pane() {
    use tui_lipan::TerminalDecoration;
    use tui_lipan::utils::spans::char_col_to_display_col;

    struct TerminalPaneFixture;

    struct State {
        snapshot: TerminalRenderSnapshot,
        query: String,
    }

    impl Component for TerminalPaneFixture {
        type Message = ();
        type Properties = ();
        type State = State;

        fn create_state(&self, _props: &Self::Properties) -> Self::State {
            let mut screen = TerminalScreen::new(14, 76, 32);
            screen.process_bytes(
                b"\x1b[2 q\x1b[1;36m$ cargo test --lib\x1b[0m\r\n\
                  \x1b[32m   Compiling tui-lipan v0.50.0\x1b[0m\r\n\
                  \x1b[4munderlined diagnostic text\x1b[0m\r\n\
                  terminal pane deterministic content\r\n\
                  test result: \x1b[1;32mok\x1b[0m. 42 passed; 0 failed\r\n",
            );
            State {
                snapshot: screen.render_snapshot(),
                query: String::new(),
            }
        }

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
            match key.code {
                KeyCode::Char('q') if ctx.state.query.is_empty() => {
                    ctx.quit();
                    KeyUpdate::handled(Update::none())
                }
                KeyCode::Char('x') => {
                    ctx.state.query.clear();
                    KeyUpdate::handled(Update::render())
                }
                KeyCode::Char(ch) => {
                    ctx.state.query.push(ch);
                    KeyUpdate::handled(Update::render())
                }
                _ => KeyUpdate::unhandled(Update::none()),
            }
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            let mut decorations = Vec::new();
            if !ctx.state.query.is_empty() {
                for (row, line) in ctx.state.snapshot.text.lines().enumerate() {
                    let spans = [Span::new(line)];
                    let mut start = 0;
                    while let Some(rel) = line[start..].find(&ctx.state.query) {
                        let byte_start = start + rel;
                        let byte_end = byte_start + ctx.state.query.len();
                        let start_col =
                            char_col_to_display_col(&spans, line[..byte_start].chars().count());
                        let end_col =
                            char_col_to_display_col(&spans, line[..byte_end].chars().count());
                        decorations.push(TerminalDecoration::highlight(
                            row,
                            start_col..end_col,
                            Style::new().bg(Color::Yellow).fg(Color::Black).bold(),
                        ));
                        start = byte_end.max(byte_start + 1);
                    }
                }
            }

            let snapshot = ctx.state.snapshot.decorated(&decorations);
            Frame::new()
                .title("Terminal Pane")
                .border(true)
                .footer_left(format!("query={}", ctx.state.query))
                .child(Terminal::new().snapshot(snapshot).focusable(false))
                .into()
        }
    }

    App::new()
        .title("baseline-terminal")
        .mouse(true)
        .mount(TerminalPaneFixture)
        .run()
        .expect("terminal pane fixture run");
}

fn fixture_images() {
    use std::io::Cursor;
    use std::sync::Arc;

    use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
    use tui_lipan::ImageProtocol;

    struct ImageFixture;

    struct State {
        png: Arc<[u8]>,
        modal_open: bool,
    }

    fn deterministic_png(width: u32, height: u32) -> Arc<[u8]> {
        let mut rgba = RgbaImage::new(width, height);
        for y in 0..height {
            for x in 0..width {
                let checker = ((x / 4 + y / 4) % 2) as u8;
                let r = (40 + (x * 180) / width.max(1)) as u8;
                let g = (30 + (y * 190) / height.max(1)) as u8;
                let b = if checker == 0 { 70 } else { 180 };
                rgba.put_pixel(x, y, Rgba([r, g, b, 255]));
            }
        }
        let mut out = Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(rgba)
            .write_to(&mut out, ImageFormat::Png)
            .expect("encode deterministic png");
        out.into_inner().into()
    }

    impl Component for ImageFixture {
        type Message = ();
        type Properties = ();
        type State = State;

        fn create_state(&self, _props: &Self::Properties) -> Self::State {
            State {
                png: deterministic_png(32, 32),
                modal_open: false,
            }
        }

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
            match key.code {
                KeyCode::Char('m') => {
                    ctx.state.modal_open = true;
                    KeyUpdate::handled(Update::render())
                }
                KeyCode::Char('c') if ctx.state.modal_open => {
                    ctx.state.modal_open = false;
                    KeyUpdate::handled(Update::render())
                }
                KeyCode::Char('q') => {
                    ctx.quit();
                    KeyUpdate::handled(Update::none())
                }
                _ => KeyUpdate::unhandled(Update::none()),
            }
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            let mut root = ZStack::new().child(
                Frame::new()
                    .title("Image Baseline")
                    .border(true)
                    .padding(1)
                    .child(
                        Image::from_bytes(Arc::clone(&ctx.state.png))
                            .protocol(ImageProtocol::Auto)
                            .width(Length::Px(16))
                            .height(Length::Px(8))
                            .key("sample-image"),
                    ),
            );
            if ctx.state.modal_open {
                root = root.child(
                    Modal::new()
                        .title("Overlay")
                        .width(Length::Px(24))
                        .height(Length::Auto)
                        .backdrop_style(Style::new().dim())
                        .child(
                            VStack::new()
                                .gap(1)
                                .child(Text::new("Modal over image"))
                                .child(Button::new("Close").key("close-image-modal")),
                        )
                        .key("image-modal"),
                );
            }
            root.into()
        }
    }

    App::new()
        .mouse(true)
        .mount(ImageFixture)
        .run()
        .expect("image fixture run");
}
