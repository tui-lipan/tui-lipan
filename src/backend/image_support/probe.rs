//! A single bounded exchange at terminal entry. The final status report orders the
//! graphics and cell-size replies, which can arrive together or in separate reads.
use super::{ImageCapabilities, ImageProtocol, Size};
#[cfg(not(unix))]
use crate::style::HostTerminalColors;
use std::time::Duration;

const QUERY_BUDGET: Duration = Duration::from_millis(200);
const KITTY_QUERY: &[u8] = b"\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\";
const STATUS: &[u8] = b"\x1b[0n";

fn has_env(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|value| !value.is_empty())
}

fn is_tmux() -> bool {
    has_env("TMUX")
        || std::env::var("TERM").is_ok_and(|value| value.starts_with("tmux"))
        || std::env::var("TERM_PROGRAM").is_ok_and(|value| value == "tmux")
}

fn should_probe_graphics() -> bool {
    // These hosts advertise protocols they do not reliably display.
    !has_env("WEZTERM_EXECUTABLE") && !has_env("KONSOLE_VERSION")
}

fn finalize(tmux: bool, probe_graphics: bool, response: Response) -> (ImageCapabilities, bool) {
    let mut host = ImageCapabilities {
        tmux,
        ..ImageCapabilities::default()
    };
    let Some(size) = response.cell.or_else(window_cell_size) else {
        return (host, false);
    };
    host.cell = size;
    host.protocol = match response.protocol.filter(|_| probe_graphics) {
        Some(protocol) => protocol,
        None if iterm_compatible(tmux) => ImageProtocol::Iterm2,
        None => ImageProtocol::Halfblocks,
    };
    (host, response.cell.is_some())
}

fn iterm_compatible(tmux: bool) -> bool {
    (tmux && (has_env("ITERM_SESSION_ID") || has_env("WEZTERM_EXECUTABLE")))
        || std::env::var("LC_TERMINAL").is_ok_and(|value| value.contains("iTerm"))
        || std::env::var("TERM_PROGRAM").is_ok_and(|value| {
            [
                "iTerm",
                "WezTerm",
                "mintty",
                "vscode",
                "Tabby",
                "Hyper",
                "rio",
                "Bobcat",
                "WarpTerminal",
            ]
            .iter()
            .any(|hint| value.contains(hint))
        })
}

#[cfg(unix)]
pub(crate) enum StartupProbePlan {
    /// tmux routes passthrough graphics to the outer terminal independently of its own DA1/palette
    /// replies, so run passthrough graphics after the unified tmux probe.
    Tmux { probe_graphics: bool },
    /// Outside tmux, cell size, SIXEL (via the shared DA1 sentinel), and usually the Kitty query
    /// ride the unified startup probe with no second round trip.
    Batched {
        probe_graphics: bool,
        kitty_probed: bool,
    },
}

#[cfg(unix)]
pub(super) fn startup_query(allow_apc_graphics: bool) -> (StartupProbePlan, Vec<u8>) {
    let tmux = is_tmux();
    let probe_graphics = should_probe_graphics();
    if tmux {
        return (StartupProbePlan::Tmux { probe_graphics }, Vec::new());
    }
    let kitty_probed = probe_graphics && allow_apc_graphics;
    let mut query = Vec::with_capacity(if kitty_probed {
        KITTY_QUERY.len() + 5
    } else {
        5
    });
    if kitty_probed {
        query.extend_from_slice(KITTY_QUERY);
    }
    query.extend_from_slice(b"\x1b[16t");
    (
        StartupProbePlan::Batched {
            probe_graphics,
            kitty_probed,
        },
        query,
    )
}

#[cfg(unix)]
pub(super) fn finish_startup(plan: StartupProbePlan, replies: &[u8]) -> (ImageCapabilities, bool) {
    match plan {
        StartupProbePlan::Tmux { probe_graphics } => {
            // Only at real terminal entry. Offscreen renderers never touch tmux.
            let _ = std::process::Command::new("tmux")
                .args(["set", "-p", "allow-passthrough", "on"])
                .output();
            let mut query = String::new();
            if probe_graphics {
                query.push_str(std::str::from_utf8(KITTY_QUERY).unwrap_or_default());
                query.push_str("\x1b[c");
            }
            query.push_str("\x1b[16t\x1b[5n");
            let response = exchange(super::passthrough(query, true).as_bytes());
            finalize(true, probe_graphics, response)
        }
        StartupProbePlan::Batched {
            probe_graphics,
            kitty_probed,
        } => {
            let mut response = Response::parse(replies, |_| {});
            if probe_graphics && !kitty_probed {
                let mut follow_up = Vec::with_capacity(KITTY_QUERY.len() + 4);
                follow_up.extend_from_slice(KITTY_QUERY);
                follow_up.extend_from_slice(b"\x1b[5n");
                if let Some(protocol) = exchange(&follow_up).protocol {
                    response.protocol = Some(protocol);
                }
            }
            finalize(false, probe_graphics, response)
        }
    }
}

#[cfg(not(unix))]
pub(super) fn query(query_colors: bool) -> (ImageCapabilities, bool, Option<HostTerminalColors>) {
    let tmux = is_tmux();
    if tmux {
        // Only at real terminal entry. Offscreen renderers never touch tmux.
        let _ = std::process::Command::new("tmux")
            .args(["set", "-p", "allow-passthrough", "on"])
            .output();
    }

    let probe_graphics = should_probe_graphics();
    let mut query = String::new();
    if probe_graphics {
        query.push_str(std::str::from_utf8(KITTY_QUERY).unwrap_or_default());
        query.push_str("\x1b[c");
    }
    query.push_str("\x1b[16t\x1b[5n");
    let response = exchange(super::passthrough(query, tmux).as_bytes());
    let colors = query_colors.then(crate::style::query_host_colors).flatten();
    let (host, cell_queried) = finalize(tmux, probe_graphics, response);
    (host, cell_queried, colors)
}

#[derive(Default)]
struct Response {
    cell: Option<Size>,
    protocol: Option<ImageProtocol>,
}

impl Response {
    /// Recognize a single reply at the front of the input, returning its byte length.
    fn consume(&mut self, input: &[u8]) -> Option<usize> {
        if let Some(body) = input.strip_prefix(b"\x1b_Gi=31;") {
            let end = body.windows(2).position(|pair| pair == b"\x1b\\")?;
            if body[..end] == *b"OK" {
                self.protocol = Some(ImageProtocol::Kitty);
            }
            return Some(input.len() - body.len() + end + 2);
        }
        let body = input.strip_prefix(b"\x1b[")?;
        let end = body
            .iter()
            .position(|byte| !matches!(byte, b'0'..=b'9' | b';' | b'?'))?;
        let args = std::str::from_utf8(&body[..end]).ok()?;
        match body[end] {
            b'n' if args == "0" => {}
            b'c' if args.starts_with('?') => {
                if args.split(';').skip(1).any(|param| param == "4") {
                    self.protocol.get_or_insert(ImageProtocol::Sixel);
                }
            }
            b't' if args.starts_with("6;") => {
                if let Some((height, width)) = args[2..].split_once(';')
                    && let (Ok(width), Ok(height)) = (width.parse(), height.parse())
                    && width != 0
                    && height != 0
                {
                    self.cell = Some(Size::new(width, height));
                }
            }
            _ => return None,
        }
        Some(end + 3)
    }

    /// Keep a position for each byte so console input events can be restored intact.
    fn parse(input: &[u8], mut consumed: impl FnMut(std::ops::Range<usize>)) -> Self {
        let mut response = Self::default();
        let mut start = 0;
        while start < input.len() {
            if let Some(len) = response.consume(&input[start..]) {
                consumed(start..start + len);
                start += len;
            } else {
                start += 1;
            }
        }
        response
    }
}

#[cfg(unix)]
fn exchange(query: &[u8]) -> Response {
    let replies =
        crate::style::terminal_colors::ask_host_during_startup(query, QUERY_BUDGET, |input| {
            input.windows(STATUS.len()).any(|seq| seq == STATUS)
        });
    Response::parse(&replies, |_| {})
}

#[cfg(windows)]
fn exchange(query: &[u8]) -> Response {
    use std::io::{IsTerminal, Write};
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::Console::{
        GetNumberOfConsoleInputEvents, INPUT_RECORD, KEY_EVENT, ReadConsoleInputW,
        WriteConsoleInputW,
    };

    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout().lock();
    if !stdin.is_terminal()
        || !stdout.is_terminal()
        || stdout
            .write_all(query)
            .and_then(|_| stdout.flush())
            .is_err()
    {
        return Response::default();
    }
    // Terminal entry has already selected raw input and is still the sole reader.
    // Wait for *records*, since a text read can block on a mouse or resize event.
    let handle = stdin.as_raw_handle();
    let mut records = Vec::new();
    let mut input = Vec::new();
    let mut indices = Vec::new();
    let deadline = std::time::Instant::now() + QUERY_BUDGET;
    let mut batch = [INPUT_RECORD::default(); 128];
    while std::time::Instant::now() < deadline {
        let mut count = 0;
        // SAFETY: stdin owns the console handle throughout and count is writable.
        #[allow(unsafe_code)]
        if unsafe { GetNumberOfConsoleInputEvents(handle, &mut count) } == 0 {
            break;
        }
        if count == 0 {
            std::thread::sleep(Duration::from_millis(1));
            continue;
        }
        let limit = count.min(batch.len() as u32);
        // SAFETY: limit fits the array. Only KEY_EVENT records access the KeyEvent union field.
        #[allow(unsafe_code)]
        unsafe {
            if ReadConsoleInputW(handle, batch.as_mut_ptr(), limit, &mut count) == 0 {
                break;
            }
            for record in &batch[..count as usize] {
                if u32::from(record.EventType) == KEY_EVENT && record.Event.KeyEvent.bKeyDown != 0 {
                    let unit = record.Event.KeyEvent.uChar.UnicodeChar;
                    input.push(u8::try_from(unit).unwrap_or(0));
                    indices.push(records.len());
                }
                records.push(*record);
            }
        }
        if input.windows(STATUS.len()).any(|seq| seq == STATUS) {
            break;
        }
    }

    let response = Response::parse(&input, |range| {
        for &index in &indices[range] {
            records[index].EventType = 0;
        }
    });
    records.retain(|record| record.EventType != 0);
    let mut pending = records.as_slice();
    while !pending.is_empty() {
        let mut count = 0;
        // SAFETY: pending points to the still-owned records returned by ReadConsoleInputW.
        #[allow(unsafe_code)]
        if unsafe { WriteConsoleInputW(handle, pending.as_ptr(), pending.len() as u32, &mut count) }
            == 0
            || count == 0
        {
            break;
        }
        pending = &pending[count as usize..];
    }
    response
}

#[cfg(not(any(unix, windows)))]
fn exchange(_: &[u8]) -> Response {
    Response::default()
}

fn window_cell_size() -> Option<Size> {
    #[cfg(unix)]
    if let Ok(size) = crate::backend::unix_input::tty::host_window_size() {
        let width = size.width.checked_div(size.columns)?;
        let height = size.height.checked_div(size.rows)?;
        if width != 0 && height != 0 {
            return Some(Size::new(width, height));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn unified_startup_probe_batches_capabilities_image_and_palette_and_keeps_input() {
        use crate::backend::host_input::pty_test::{
            child_report, read_child_until, run_on_pty_with,
        };
        use crate::style::{CaretShape, Color, TerminalCursorStyle};
        use std::io::Write;

        if let Some(report) = child_report() {
            report.line("ready", 1);
            let (plan, image_query) = startup_query(true);
            let outcome =
                crate::style::terminal_colors::query_host_startup_probe(&image_query, false, true)
                    .expect("startup probe");
            let (host, cell_queried) = finish_startup(plan, &outcome.replies);
            report.line("keyboard", outcome.capabilities.keyboard_enhancement);
            report.line("pixel_mouse", outcome.capabilities.pixel_mouse);
            report.line(
                "cursor",
                outcome.cursor_style
                    == Some(TerminalCursorStyle {
                        shape: CaretShape::Bar,
                        blinking: false,
                    }),
            );
            report.line("dnd", crate::style::host_speaks_drag_and_drop());
            report.line("cell", cell_queried && host.font_size() == Size::new(9, 21));
            report.line("sixel", host.protocol == ImageProtocol::Sixel);
            report.line(
                "colors",
                outcome.colors.is_some_and(|c| {
                    c.fg == Color::Rgb(255, 0, 0)
                        && c.bg == Color::Rgb(0, 0, 255)
                        && c.reported_ansi(3) == Some(Color::Rgb(0, 255, 0))
                }),
            );
            report.line("input", crate::style::startup_input::take() == b"ab");
            return;
        }

        let (_, module) = module_path!().split_once("::").unwrap();
        let name = format!(
            "{module}::unified_startup_probe_batches_capabilities_image_and_palette_and_keeps_input"
        );
        let report = run_on_pty_with(
            &name,
            |cmd| {
                for key in [
                    "TMUX",
                    "TERM_PROGRAM",
                    "WEZTERM_EXECUTABLE",
                    "KONSOLE_VERSION",
                    "TUI_LIPAN_IMAGE_PROTOCOL",
                ] {
                    cmd.env_remove(key);
                }
                cmd.env("TERM", "xterm-256color");
            },
            |master| {
                let mut tty = std::fs::File::from(master);
                let mut output = Vec::new();
                read_child_until(&mut tty, &mut output, b"\x1b[6n\x1b[c");
                assert_eq!(output.windows(3).filter(|s| *s == b"\x1b[c").count(), 1);
                assert!(
                    !output.windows(4).any(|s| s == b"\x1b[5n"),
                    "outside tmux the unified probe uses a single DA1 sentinel without DSR"
                );
                assert!(output.windows(4).any(|s| s == b"\x1b[?u"));
                assert!(output.windows(6).any(|s| s == b"\x1b]4;3;"));
                assert!(output.windows(5).any(|s| s == b"\x1b[16t"));
                tty.write_all(
                b"a\x1b[1;1R\x1b[?5u\x1b[?1016;2$y\x1bP1$r6 q\x1b\\\x1b[6;21;9t\x1b]72;t=q\x1b\\",
            )
            .unwrap();
                tty.write_all(
                b"\x1b]4;3;rgb:00/ff/00\x07\x1b]10;rgb:ff/00/00\x07\x1b]11;rgb:00/00/ff\x07b\x1b[1;1R\x1b[?64;4c",
            )
            .unwrap();
                tty
            },
        );
        for field in [
            "keyboard",
            "pixel_mouse",
            "cursor",
            "dnd",
            "cell",
            "sixel",
            "colors",
            "input",
        ] {
            assert_eq!(report[field], "true", "{field}");
        }
    }

    #[test]
    fn graphics_replies_preserve_input_and_prefer_kitty_over_sixel() {
        let input = b"a\x1b_Gi=31;OK\x1b\\\x1b[A\x1b[?64;4;22c\x1b[6;21;9t\x1b[0n\r";
        let mut kept = input.to_vec();
        let host = Response::parse(input, |range| kept[range].fill(0));
        kept.retain(|byte| *byte != 0);
        assert_eq!(kept, b"a\x1b[A\r");
        assert_eq!(host.cell, Some(Size::new(9, 21)));
        assert_eq!(host.protocol, Some(ImageProtocol::Kitty));
    }

    #[test]
    fn failed_kitty_probe_leaves_sixel_and_rejects_invalid_sizes() {
        let host = Response::parse(
            b"\x1b[?64;4c\x1b_Gi=31;EINVAL\x1b\\\x1b[6;0;8t\x1b[6;12;70000t",
            |_| {},
        );
        assert_eq!(host.cell, None);
        assert_eq!(host.protocol, Some(ImageProtocol::Sixel));
        assert_eq!(Response::parse(b"\x1b[?64;14c", |_| {}).protocol, None);
    }
}
