//! Runs the same PTY output through every implemented engine and compares what a screen reports.
//!
//! Alacritty is the reference. An engine joins [`ENGINES`] once it can be constructed; until then
//! the harness only checks that the reference agrees with itself and that the comparison is not
//! vacuous.

use std::ops::ControlFlow;

use super::super::{SemanticMark, TerminalScreen};
use super::{ENGINES, TerminalEngineKind};
use crate::style::Span;

#[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
#[test]
fn native_compact_text_matches_cell_export_after_eviction_and_resize() {
    use super::{Engine, TerminalEngine};

    let mut screen = TerminalScreen::with_engine(TerminalEngineKind::Native, 3, 10, 25);
    for _ in 0..3 {
        for line in [
            "plain 101",
            "plain 102",
            "plain 10é",
            "abc      rest",
            "abc       rest",
            "\x1b[32mstyled  ",
            "\x1b[8msecret",
            "\x1b[1mbold  ",
            "x\ty",
            "abc\t",
            "X\u{301}",
            "界文",
            "Ça va",
            "新しい文章",
            "字\u{10eeee}界",
            "123456789界",
            "",
            "    ",
            "end",
        ] {
            screen.process_bytes(format!("{line}\x1b[m\r\n").as_bytes());
        }
    }
    for cols in [10, 7, 16] {
        screen.resize(3, cols);
        let Engine::Native(engine) = &screen.engine else {
            unreachable!()
        };
        let mut expected = String::new();
        for i in 0..screen.total_text_lines() {
            if i > 0 {
                expected.push('\n');
            }
            lipan_vt::integration::push_plain_line_text(&engine.row(i), &mut expected);
        }
        assert_eq!(screen.export_text(0, usize::MAX), expected);
    }
}

/// Everything a screen reports that an engine decides.
#[derive(Debug, PartialEq)]
struct Observation {
    text: Vec<String>,
    logical: Vec<String>,
    spans: Vec<Vec<Span>>,
    wrapped_rows: Vec<bool>,
    hyperlinks: Vec<(usize, std::ops::Range<usize>, String)>,
    cursor: (u16, u16, bool),
    cursor_style: (crate::style::CaretShape, bool),
    history: usize,
    /// Evicted lines and history epoch: what absolute line numbers mean.
    lineage: (u64, u64),
    scroll_offset: usize,
    alternate: bool,
    key_modes: super::super::super::TerminalKeyModes,
    mouse_mode: super::super::super::MouseModeState,
    title: Option<String>,
    bells: u64,
    responses: Vec<Vec<u8>>,
    clipboard: Vec<super::super::TerminalClipboardEvent>,
    semantic: super::super::super::TerminalSemanticState,
    marks: Vec<SemanticMark>,
    last_output: Option<String>,
    /// What [`Step::ReadPrimary`] steps returned: the last command's output and the replay export.
    reads: Vec<(Option<String>, Vec<u8>)>,
}

fn observe(kind: TerminalEngineKind, chunks: &[&[u8]], size: (u16, u16, usize)) -> Observation {
    let (rows, cols, scrollback) = size;
    let mut screen = TerminalScreen::with_engine(kind, rows, cols, scrollback);
    let mut responses = Vec::new();
    for chunk in chunks {
        screen.process_bytes(chunk);
        responses.extend(screen.drain_responses());
    }
    observe_screen(&mut screen, responses)
}

/// What `screen` reports now, with the replies collected while it was fed.
fn observe_screen(screen: &mut TerminalScreen, responses: Vec<Vec<u8>>) -> Observation {
    let snapshot = screen.render_snapshot();
    let mut logical = Vec::new();
    let _ = screen.try_for_each_logical_text_line(0, usize::MAX, |line| {
        logical.push(line.text().to_owned());
        ControlFlow::Continue(())
    });
    Observation {
        text: screen.text_lines(0, screen.total_text_lines()),
        logical,
        spans: snapshot.color_lines.to_vec(),
        wrapped_rows: snapshot.wrapped_rows.to_vec(),
        hyperlinks: snapshot
            .hyperlinks
            .iter()
            .map(|link| {
                (
                    link.row,
                    link.start_col..link.end_col,
                    link.uri.as_ref().to_owned(),
                )
            })
            .collect(),
        cursor: (
            snapshot.cursor_row,
            snapshot.cursor_col,
            snapshot.cursor_visible,
        ),
        cursor_style: (snapshot.cursor_shape, snapshot.cursor_blinking),
        history: snapshot.total_scrollback_rows,
        lineage: (snapshot.evicted_lines, snapshot.history_epoch),
        scroll_offset: snapshot.scrollback_offset,
        alternate: screen.is_alternate_screen(),
        key_modes: screen.key_modes(),
        mouse_mode: screen.mouse_mode(),
        title: screen.title(),
        bells: screen.bell_count(),
        responses,
        clipboard: screen.drain_clipboard_events(),
        semantic: screen.semantic_state(),
        marks: screen.semantic_marks(),
        last_output: screen.export_last_command_output(),
        reads: Vec::new(),
    }
}

/// PTY output covering what the screen asks of an engine.
const CORPUS: &[(&str, &[&[u8]])] = &[
    (
        "styles",
        &[
            b"\x1b[1;31mbold red\x1b[0m \x1b[38;5;1midx\x1b[0m \x1b[4:3;58;2;1;2;3mcurl\x1b[0m\r\n\
            \x1b[2;3;7;9mdim it rev strike\x1b[0m \x1b[8mhidden\x1b[0m\r\n",
        ],
    ),
    (
        "wide-and-combining",
        &["東京 e\u{301} 🦀 wrap-around-the-edge-of-a-narrow-screen\r\n".as_bytes()],
    ),
    (
        "hyperlinks",
        &[b"\x1b]8;id=a;https://example.com\x1b\\link\x1b]8;;\x1b\\ text\r\n"],
    ),
    (
        "shell-integration",
        &[
            b"\x1b]7;file://host/tmp/work\x1b\\\x1b]133;A\x1b\\$ \x1b]133;B\x1b\\ls\r\n",
            b"\x1b]133;C\x1b\\one\r\ntwo\r\n\x1b]133;D;0\x1b\\\x1b]133;A\x1b\\$ ",
        ],
    ),
    (
        "synchronized-update",
        &[
            b"\x1b[?2026h\x1b]133;A\x1b\\$ ls\r\n\x1b]133;C\x1b\\",
            b"one\r\n\x1b[?2026l\x1b]133;D;0\x1b\\\x1b]133;A\x1b\\$ ",
        ],
    ),
    (
        "alternate-screen",
        &[
            b"\x1b]133;C\x1b\\files\r\n\x1b]133;D;0\x1b\\",
            b"\x1b[?1049h\x1b[2;3Hvim-ui\x1b[?1000h\x1b[?1006h\x1b[?2004h",
        ],
    ),
    (
        "modes-and-queries",
        &[b"\x1b[?1h\x1b[>1u\x1b[?1016h\x1b[5 q\x1b]0;title\x07\x07\x1b[c\x1b[6n\x1b[>q"],
    ),
    ("clipboard", &[b"\x1b]52;c;aGVsbG8=\x07"]),
    (
        "unsupported-in-band-size-reports",
        &[b"\x1b[?2048$p\x1b[?2048h\x1b[?2048$p\x1b[6n"],
    ),
    (
        "scrollback-eviction",
        &[b"1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7\r\n8\r\n9\r\n10\r\n11\r\n12\r\n"],
    ),
    (
        // What the shell integration sends after every command, on the primary screen.
        "leave-alternate-on-primary",
        &[
            b"$ ls\r\none\r\n",
            b"\x1b]133;D;0\x1b\\\x1b[?1049l\x1b[?1000l\x1b[?2004l\x1b[?1l\x1b>",
            b"\x1b]133;A\x1b\\$ ",
            b"\x1b[?1049l",
            b"pwd",
        ],
    ),
    (
        "hard-reset",
        &[b"\x1b]133;A\x1b\\$ old\r\n\x1bc\x1b]133;A\x1b\\$ new"],
    ),
];

const SIZE: (u16, u16, usize) = (4, 24, 5);

#[test]
fn every_engine_reports_what_alacritty_reports() {
    let mut failures = Vec::new();
    for (name, chunks) in CORPUS {
        let reference = observe(TerminalEngineKind::Alacritty, chunks, SIZE);
        for &kind in ENGINES {
            let actual = observe(kind, chunks, SIZE);
            if actual != reference {
                failures.push(format!(
                    "{kind:?} diverges from Alacritty on {name}:\n  alacritty: {reference:?}\n  {kind:?}: {actual:?}"
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Negative control: the observation must see a difference an engine could plausibly get wrong,
/// or the comparison above proves nothing.
#[test]
fn observations_tell_corpus_cases_apart() {
    let observations: Vec<_> = CORPUS
        .iter()
        .map(|(_, chunks)| observe(TerminalEngineKind::Alacritty, chunks, SIZE))
        .collect();
    for (index, observation) in observations.iter().enumerate() {
        for other in &observations[index + 1..] {
            assert_ne!(observation, other);
        }
    }
    let shifted = observe(
        TerminalEngineKind::Alacritty,
        &[b"\x1b]133;A\x1b\\$ old\r\n\x1bc\x1b]133;A\x1b\\\r\n$ new"],
        SIZE,
    );
    assert_ne!(shifted, observations[CORPUS.len() - 1]);
}

/// Scrollback at scale: the history exposed, the lines evicted and the semantic marks that
/// survive must match Alacritty exactly, though libghostty prunes whole pages.
#[test]
fn scrollback_accounting_matches_alacritty_at_scale() {
    let mut output = Vec::new();
    for line in 0..20_000 {
        if line % 100 == 0 {
            output.extend_from_slice(b"\x1b]133;A\x1b\\$ \x1b]133;C\x1b\\");
        }
        output.extend_from_slice(format!("line {line}\r\n").as_bytes());
        if line == 12_345 {
            output.extend_from_slice(b"\x1b[3J");
        }
    }
    for scrollback in [0, 3, 1000, 5000] {
        let observe = |kind: TerminalEngineKind| {
            let mut screen = TerminalScreen::with_engine(kind, 24, 80, scrollback);
            for chunk in output.chunks(65_536) {
                screen.process_bytes(chunk);
            }
            let total = screen.total_text_lines();
            (
                screen.total_scrollback_rows(),
                screen.scrollback_lineage(),
                screen.text_lines(0, 3),
                screen.text_lines(total.saturating_sub(3), total),
                screen.semantic_marks(),
            )
        };
        let reference = observe(TerminalEngineKind::Alacritty);
        assert!(reference.0 <= scrollback);
        for &kind in ENGINES {
            assert_eq!(observe(kind), reference, "{kind:?} scrollback {scrollback}");
        }
    }
}

/// The hidden history margin is sized from the page size at the screen's width; eviction counts
/// must stay exact at narrow and wide screens, for bursts of bare line feeds, and for one long
/// line that wraps across far more rows than a piece of a write may push.
#[test]
fn scrollback_accounting_matches_alacritty_across_widths_and_bursts() {
    let long_line = "x".repeat(200_000);
    let bursts: [(&str, Vec<u8>); 3] = [
        (
            "numbered lines",
            (0..12_000)
                .flat_map(|line| format!("\x1b]133;A\x1b\\{line}\r\n").into_bytes())
                .collect(),
        ),
        (
            "bare line feeds",
            [b"mark".as_slice(), &[b'\n'; 30_000], b"end"].concat(),
        ),
        (
            "one long line",
            format!("start\r\n{long_line}\r\nend").into_bytes(),
        ),
    ];
    for cols in [20, 80, 200] {
        for (name, bytes) in &bursts {
            for scrollback in [0, 50, 3000] {
                let observe = |kind: TerminalEngineKind| {
                    let mut screen = TerminalScreen::with_engine(kind, 24, cols, scrollback);
                    for chunk in bytes.chunks(100_000) {
                        screen.process_bytes(chunk);
                    }
                    let total = screen.total_text_lines();
                    (
                        screen.total_scrollback_rows(),
                        screen.scrollback_lineage(),
                        screen.text_lines(0, 2),
                        screen.text_lines(total.saturating_sub(2), total),
                        screen.semantic_marks().len(),
                    )
                };
                let reference = observe(TerminalEngineKind::Alacritty);
                for &kind in ENGINES {
                    assert_eq!(
                        observe(kind),
                        reference,
                        "{kind:?} {name}, {cols} columns, scrollback {scrollback}"
                    );
                }
            }
        }
    }
}

/// Compressing idle history changes nothing a screen reports, and stops once done.
#[test]
fn idle_compression_keeps_contents() {
    for &kind in ENGINES {
        let mut screen = TerminalScreen::with_engine(kind, 24, 80, 5000);
        for line in 0..6000 {
            screen.process_bytes(format!("\x1b[3{}mline {line}\x1b[0m\r\n", line % 8).as_bytes());
        }
        let before = (
            screen.text_lines(0, screen.total_text_lines()),
            screen.render_snapshot().color_lines,
        );
        let mut steps = 0;
        while screen.compress_idle() {
            steps += 1;
            assert!(steps < 100_000, "{kind:?} compression never finishes");
        }
        assert!(
            !screen.compress_idle(),
            "{kind:?} has nothing left until new output"
        );
        screen.set_scrollback(1);
        screen.set_scrollback(0);
        let after = (
            screen.text_lines(0, screen.total_text_lines()),
            screen.render_snapshot().color_lines,
        );
        assert_eq!(after, before, "{kind:?}");
    }
}

/// Shrinking a full-screen application keeps the cursor's row and removes only the
/// necessary rows above it. Follow-up output also checks wrap, origin and saved state.
#[test]
fn alternate_resize_matches_alacritty() {
    let cases: &[(&str, &[u8], &[u8])] = &[
        ("top", b"\x1b[1;1H", b"X"),
        ("middle", b"\x1b[3;3H", b"X"),
        ("below cut", b"\x1b[5;3H", b"X"),
        ("bottom", b"\x1b[6;3H", b"X"),
        (
            "origin and margins",
            b"\x1b[2;5r\x1b[?6h\x1b[2;3H",
            b"X\x1b[1;1HY",
        ),
        ("pending wrap", b"\x1b[2;10HZ", b"X"),
        ("bottom pending wrap", b"\x1b[6;10HZ", b"X"),
        (
            "saved pending wrap",
            b"\x1b[5;10HZ\x1b7\x1b[1;1H",
            b"\x1b8X",
        ),
        (
            "saved style",
            b"\x1b[32m\x1b[2;4H\x1b7\x1b[31m\x1b[1;1H",
            b"\x1b8X",
        ),
        (
            "saved cursor above cut",
            b"\x1b[2;4H\x1b7\x1b[1;1H",
            b"\x1b8X",
        ),
        (
            "saved cursor below cut",
            b"\x1b[6;4H\x1b7\x1b[1;1H",
            b"\x1b8X",
        ),
        (
            "saved cursor with scrolling",
            b"\x1b[2;4H\x1b7\x1b[6;1H",
            b"\x1b8X",
        ),
        ("partial CSI", b"\x1b[1;1H\x1b[", b"2;2HX"),
        ("partial OSC", b"\x1b[1;1H\x1b]0;resize", b" title\x07X"),
        ("partial UTF-8", b"\x1b[1;1H\xe6", b"\x9d\xb1"),
    ];
    for (name, setup, after) in cases {
        let observe = |kind| {
            let mut screen = TerminalScreen::with_engine(kind, 6, 10, 20);
            screen.process_bytes(b"primary\x1b[?2048h\x1b[?1049h");
            for row in 0..6 {
                screen.process_bytes(format!("\x1b[{};1Hrow{row}", row + 1).as_bytes());
            }
            screen.process_bytes(setup);
            screen.resize(3, 10);
            let shrunk = screen.render_snapshot();
            screen.process_bytes(after);
            let written = screen.render_snapshot();
            screen.resize(6, 10);
            let grown = screen.render_snapshot();
            screen.process_bytes(b"\x1b[?1049l");
            let primary = screen.render_snapshot();
            assert!(
                screen.drain_responses().is_empty(),
                "{kind:?}: resize reports stay disabled"
            );
            [shrunk, written, grown, primary].map(|snapshot| {
                (
                    snapshot.color_lines,
                    snapshot.wrapped_rows,
                    snapshot.cursor_row,
                    snapshot.cursor_col,
                    snapshot.total_scrollback_rows,
                )
            })
        };
        let reference = observe(TerminalEngineKind::Alacritty);
        for &kind in ENGINES {
            assert_eq!(observe(kind), reference, "{kind:?}: {name}");
        }
    }
}

/// Cropping can retire whole native pages, including pages referenced by saved state.
#[test]
fn alternate_resize_across_pages_matches_alacritty() {
    for cursor in [0, 125, 250, 499] {
        let observe = |kind| {
            let mut screen = TerminalScreen::with_engine(kind, 500, 200, 0);
            screen.process_bytes(b"\x1b[?1049h");
            for row in 0..500 {
                screen.process_bytes(format!("\x1b[{};1Hrow{row}", row + 1).as_bytes());
            }
            screen.process_bytes(format!("\x1b[490;4H\x1b7\x1b[{};3H", cursor + 1).as_bytes());
            screen.resize(100, 200);
            let shrunk = screen.text_lines(0, screen.total_text_lines());
            screen.process_bytes(b"X\x1b8Y");
            screen.resize(500, 200);
            let grown = screen.text_lines(0, screen.total_text_lines());
            (shrunk, grown)
        };
        let reference = observe(TerminalEngineKind::Alacritty);
        for &kind in ENGINES {
            assert_eq!(observe(kind), reference, "{kind:?}: cursor row {cursor}");
        }
    }
}

/// Each engine must report the same state however `process_bytes` splits `stream`: at every
/// single position, and in the given multi-split patterns (piece lengths, repeated). Returns one
/// failure per engine at most.
fn split_failures(
    name: &str,
    stream: &[u8],
    size: (u16, u16, usize),
    patterns: &[&[usize]],
) -> Vec<String> {
    let mut failures = Vec::new();
    for &kind in ENGINES {
        let whole = observe(kind, &[stream], size);
        let mut splits: Vec<Vec<&[u8]>> = (1..stream.len())
            .map(|cut| vec![&stream[..cut], &stream[cut..]])
            .collect();
        for pattern in patterns {
            let mut pieces = Vec::new();
            let mut start = 0;
            for &len in pattern.iter().cycle() {
                if start >= stream.len() {
                    break;
                }
                let end = (start + len.max(1)).min(stream.len());
                pieces.push(&stream[start..end]);
                start = end;
            }
            splits.push(pieces);
        }
        if let Some(pieces) = splits
            .iter()
            .find(|pieces| observe(kind, pieces, size) != whole)
        {
            let split = observe(kind, pieces, size);
            let lengths: Vec<usize> = pieces.iter().map(|piece| piece.len()).collect();
            failures.push(format!(
                "{kind:?} {name}: pieces {lengths:?}\n  whole: {whole:?}\n  split: {split:?}"
            ));
        }
    }
    failures
}

/// Shells send `?1049l` after every command; on the primary screen it must stay a no-op however
/// the PTY read splits it (libghostty would restore a saved cursor, (0, 0) if none).
#[test]
fn leaving_the_alternate_screen_on_the_primary_is_split_invariant() {
    let stream =
        b"$ ls\r\none\r\n\x1b]133;D;0\x1b\\\x1b[?1049l\x1b[?1047l\x1b[?47l\x1b]133;A\x1b\\$ ";
    let failures = split_failures("redundant ?1049l", stream, SIZE, &[&[1], &[3, 1, 2]]);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// `ED 3` while the viewport is scrolled into history: the clear, the eviction count and where
/// the viewport lands must not depend on how the sequence is split.
#[test]
fn clearing_history_while_scrolled_is_split_invariant() {
    let mut history = b"\x1b]133;A\x1b\\$ a\r\n\x1b]133;C\x1b\\".to_vec();
    for line in 0..20 {
        history.extend_from_slice(format!("{line}\r\n").as_bytes());
    }
    let rest: &[u8] = b"\x1b]133;D;0\x1b\\x\x1b[3Jy\r\n\x1b]133;A\x1b\\$ b";
    let size = (4, 24, 5);
    let run = |kind, pieces: &[&[u8]]| {
        let mut screen = TerminalScreen::with_engine(kind, size.0, size.1, size.2);
        screen.process_bytes(&history);
        screen.set_scrollback(3);
        let mut responses = screen.drain_responses();
        for piece in pieces {
            screen.process_bytes(piece);
            responses.extend(screen.drain_responses());
        }
        observe_screen(&mut screen, responses)
    };
    let reference = run(TerminalEngineKind::Alacritty, &[rest]);
    let mut failures = Vec::new();
    for &kind in ENGINES {
        let whole = run(kind, &[rest]);
        if whole != reference {
            failures.push(format!(
                "{kind:?} whole differs from Alacritty:\n  {reference:?}\n  {whole:?}"
            ));
        }
        for cut in 1..rest.len() {
            let split = run(kind, &[&rest[..cut], &rest[cut..]]);
            if split != whole {
                failures.push(format!(
                    "{kind:?} split at {cut}:\n  whole: {whole:?}\n  split: {split:?}"
                ));
                break;
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// A host resize while a prompt is active must not disturb a sequence the child left unfinished:
/// the continuation completes it exactly as it would have without the resize.
#[test]
fn prompt_resize_keeps_unfinished_sequences() {
    let before: &[u8] = b"out\r\n\x1b]133;A\x1b\\$ make && run ";
    let cases: [(&str, &[u8], &[u8]); 7] = [
        ("nothing pending (control)", b"", b"X"),
        ("saved cursor", b"\x1b7", b"\x1b8X"),
        ("origin mode", b"\x1b[2;4r\x1b[?6h", b"X\x1b[?6l\x1b[r"),
        // `before` leaves the cursor at column 14; ten more cells fill the row to its last column.
        ("pending wrap", b"tencharsxx", b"Y"),
        ("CSI", b"\x1b[1;", b"31mX\x1b[0m"),
        ("OSC", b"\x1b]0;ti", b"tle\x07X"),
        ("UTF-8", b"\xe6\x9d", b"\xb1X"),
    ];
    let mut failures = Vec::new();
    for (name, head, tail) in cases {
        for (rows, cols) in [(6, 24), (4, 16), (5, 30)] {
            let run = |kind| {
                let mut screen = TerminalScreen::with_engine(kind, 4, 24, 5);
                screen.process_bytes(before);
                screen.process_bytes(head);
                let mut responses = screen.drain_responses();
                screen.resize(rows, cols);
                screen.process_bytes(tail);
                responses.extend(screen.drain_responses());
                observe_screen(&mut screen, responses)
            };
            let reference = run(TerminalEngineKind::Alacritty);
            for &kind in ENGINES {
                let actual = run(kind);
                if actual != reference {
                    failures.push(format!(
                        "{kind:?} {name} resized to {rows}x{cols}:\n  alacritty: {reference:?}\n  {kind:?}: {actual:?}"
                    ));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
/// Reading the primary screen under a running alternate-screen application (the last command's
/// output, a replay export) must not change what the application sees next: its saved cursor, a
/// pending wrap, and a sequence it left unfinished.
#[test]
fn primary_reads_leave_the_alternate_screen_application_untouched() {
    let before: &[u8] =
        b"\x1b]2;shell title\x1b\\\x1b]133;A\x1b\\$ \x1b]133;B\x1b\\ls\r\n\x1b]133;C\x1b\\\x1b[32mout\x1b[0m\r\n\
        \x1b]133;D;0\x1b\\\x1b]133;A\x1b\\$ vim\r\n\
        \x1b[?1049h\x1b[2;3Hab\x1b7\x1b[1;21Hedge\x1b[3";
    let tail: &[u8] = b"1mZ\x1b[0m\x1b8Y";
    let replay_of = |kind| {
        let mut screen = TerminalScreen::with_engine(kind, 4, 24, 5);
        screen.process_bytes(before);
        let mut replay = Vec::new();
        screen.write_replay_bytes(&mut replay).unwrap();
        replay
    };
    // Some engines also export a saved cursor or a pending wrap. Check
    // the restored state on the same receiver for each producer.
    let reference_replay = replay_of(TerminalEngineKind::Alacritty);
    for &kind in ENGINES {
        assert_eq!(
            observe(
                TerminalEngineKind::Alacritty,
                &[&replay_of(kind)],
                (4, 24, 5)
            ),
            observe(
                TerminalEngineKind::Alacritty,
                &[&reference_replay],
                (4, 24, 5)
            ),
            "{kind:?} replay export"
        );
    }
    let run = |kind, read: bool| {
        let mut screen = TerminalScreen::with_engine(kind, 4, 24, 5);
        screen.process_bytes(before);
        let mut responses = screen.drain_responses();
        if read {
            assert_eq!(screen.export_last_command_output().as_deref(), Some("out"));
            let mut replay = Vec::new();
            screen.write_replay_bytes(&mut replay).unwrap();
            assert!(!replay.is_empty());
        }
        screen.process_bytes(tail);
        responses.extend(screen.drain_responses());
        observe_screen(&mut screen, responses)
    };
    let reference = run(TerminalEngineKind::Alacritty, false);
    let mut failures = Vec::new();
    for &kind in ENGINES {
        for read in [false, true] {
            let actual = run(kind, read);
            if actual != reference {
                failures.push(format!(
                    "{kind:?} (read: {read}):\n  alacritty: {reference:?}\n  {kind:?}: {actual:?}"
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Past the continuation limit a snapshot cannot carry the unfinished sequence, so the Ghostty
/// engine reads an empty primary screen instead; the running application is still untouched.
#[cfg(feature = "terminal-ghostty")]
#[test]
fn primary_reads_past_the_continuation_limit_are_empty_and_harmless() {
    let mut screen = TerminalScreen::with_engine(TerminalEngineKind::Ghostty, 4, 24, 5);
    screen.process_bytes(b"\x1b]133;A\x1b\\$ \x1b]133;C\x1b\\out\r\n\x1b]133;D;0\x1b\\");
    screen.process_bytes(b"\x1b[?1049h\x1b[2;3Hab\x1b]2;");
    let title = vec![b'x'; 5 << 20];
    screen.process_bytes(&title);
    // The marks are still there; the stand-in primary screen they point into is blank.
    assert_eq!(screen.export_last_command_output().as_deref(), Some(""));
    screen.process_bytes(b"\x07Z");
    assert_eq!(screen.render_snapshot().cursor_col, 5);
}

/// One step of a chunk-invariance scenario.
#[derive(Clone, Copy)]
enum Step<'a> {
    /// Child output, split as the run asks.
    Write(&'a [u8]),
    /// A host resize to (rows, cols).
    Resize(u16, u16),
    /// The host reads the primary screen: the last command's output and a replay export.
    ReadPrimary,
}

/// A named chunk-invariance scenario: screen size (rows, cols, scrollback) and its steps.
type Scenario<'a> = (&'static str, (u16, u16, usize), Vec<Step<'a>>);

/// How a run splits its writes.
#[derive(Clone, Copy, Debug)]
enum Split<'a> {
    Whole,
    /// Write step `step` in two at byte `at`; the others whole.
    At {
        step: usize,
        at: usize,
    },
    /// Every write in pieces of these lengths, repeated.
    Pattern(&'a [usize]),
}

fn run_steps(
    kind: TerminalEngineKind,
    size: (u16, u16, usize),
    steps: &[Step<'_>],
    split: Split<'_>,
) -> Observation {
    let mut screen = TerminalScreen::with_engine(kind, size.0, size.1, size.2);
    let mut responses = Vec::new();
    let mut reads = Vec::new();
    for (index, step) in steps.iter().enumerate() {
        match *step {
            Step::Write(bytes) => {
                let pieces: Vec<&[u8]> = match split {
                    Split::At { step, at } if step == index => vec![&bytes[..at], &bytes[at..]],
                    Split::Pattern(lengths) => {
                        let mut pieces = Vec::new();
                        let mut start = 0;
                        for &len in lengths.iter().cycle() {
                            if start >= bytes.len() {
                                break;
                            }
                            let end = (start + len.max(1)).min(bytes.len());
                            pieces.push(&bytes[start..end]);
                            start = end;
                        }
                        pieces
                    }
                    _ => vec![bytes],
                };
                for piece in pieces {
                    screen.process_bytes(piece);
                }
            }
            Step::Resize(rows, cols) => screen.resize(rows, cols),
            Step::ReadPrimary => {
                let mut replay = Vec::new();
                screen.write_replay_bytes(&mut replay).unwrap();
                reads.push((screen.export_last_command_output(), replay));
            }
        }
        responses.extend(screen.drain_responses());
    }
    let mut observation = observe_screen(&mut screen, responses);
    observation.reads = reads;
    observation
}

/// The state a screen reaches must depend only on the bytes and the host's operations, never on
/// how `process_bytes` happened to split the bytes, and never on whether the host read the
/// screen. Every write of every scenario is split at every byte, and all writes together in a
/// few multi-split patterns. Each engine must match its own unsplit run, and every engine must
/// match Alacritty.
#[test]
fn every_engine_is_chunk_invariant() {
    let mut ed3 = b"\x1b]133;A\x1b\\$ a\r\n\x1b]133;C\x1b\\".to_vec();
    for line in 0..12 {
        ed3.extend_from_slice(format!("{line}\r\n").as_bytes());
    }
    ed3.extend_from_slice(b"\x1b]133;D;0\x1b\\\x1b]133;A\x1b\\$ b\r\n\x1b[3J\x1b]133;C\x1b\\8\r\n");
    let graphemes =
        "e\u{301} 1\u{fe0f}\u{20e3} \u{1100}\u{1161}\u{11a8} 👨\u{200d}👩\u{200d}👧 \u{2764}\u{fe0f}x\r\n"
            .repeat(2);
    // Reads of at least 16 bytes take the run parser. Splitting them at
    // every byte cuts each escape sequence, which the next read completes.
    let escapes: &[u8] = b"one \x1b(0lqk\x1b(B two \x1b7\x1b[2;5Hx\x1b8 three \x1b=\x1b> \
        four \x1b[2 q\x1b[3 q five \x1bM\x1bD\x1bE six\r\n";
    let sgr: &[u8] = b"\x1b[1;31mred\x1b[22;39m plain \x1b[38;5;123mx\x1b[38:2::1:2:3my\
        \x1b[48;2;9;8;7mz\x1b[m\x1b[4:3mcurl\x1b[59m\x1b[58:5:9mu\x1b[0m \x1b[;1mA\x1b[m\
        \x1b[>4;2mB\x1b[?25l C\r\n";
    // Styled records crossing the bottom row go to history in batches,
    // and identical ones as counted copies.
    let mut records = Vec::new();
    for i in 0..6 {
        records.extend(format!("\x1b[3{}mrow {i}\x1b[1m!\x1b[m tail\r\n", i % 7).bytes());
    }
    records.extend(b"\x1b[32mgreen same\x1b[m\r\n".repeat(6));
    records.extend(b"\x1b]8;;http://x\x1b\\link\x1b]8;;\x1b\\ \x1b[7mrev\r\n\r\n\x1b[mend\r\n");
    // Cached SGR transitions leave a background pen behind the scenes;
    // the rows the batch scrolls in must still be blank.
    for i in 0..6 {
        records.extend(format!("\x1b[0;1;31;46m{i}\x1b[0;39;49m\r\n").bytes());
    }
    let scenarios: [Scenario<'_>; 9] = [
        ("escapes inside runs", (4, 40, 5), vec![Step::Write(escapes)]),
        (
            "synchronized frames with runs",
            (4, 40, 5),
            vec![Step::Write(
                b"\x1b[?2026hframe one, the first line\r\nline two\x1b[?2026l\
                \x1b[?2026h\x1b[Hframe two \x1b[1mbold\x1b[m tail\x1b[?2026l after",
            )],
        ),
        ("SGR forms", (4, 40, 5), vec![Step::Write(sgr)]),
        (
            "styled records into history",
            (4, 40, 5),
            vec![Step::Write(&records), Step::ReadPrimary],
        ),
        (
            "redundant ?1049l on the primary screen",
            (4, 24, 5),
            vec![Step::Write(
                b"$ ls\r\none\r\n\x1b]133;D;0\x1b\\\x1b[?1049l\x1b[?1047l\x1b]133;A\x1b\\$ ",
            )],
        ),
        ("ED 3 with history and marks", (4, 24, 5), vec![Step::Write(&ed3)]),
        ("graphemes", (4, 40, 5), vec![Step::Write(graphemes.as_bytes())]),
        (
            "prompt resizes with unfinished CSI, OSC and UTF-8",
            (4, 24, 5),
            vec![
                Step::Write(b"out\r\n\x1b]133;A\x1b\\$ cmd \x1b[1;"),
                Step::Resize(6, 16),
                Step::Write(b"31mX\x1b[0m\x1b]0;ti"),
                Step::Resize(4, 24),
                Step::Write(b"tle\x07\xe6\x9d"),
                Step::Resize(5, 20),
                Step::Write(b"\xb1Y"),
            ],
        ),
        (
            "alternate-screen application read and continued",
            (4, 24, 5),
            vec![
                Step::Write(
                    b"\x1b]133;A\x1b\\$ \x1b]133;B\x1b\\ls\r\n\x1b]133;C\x1b\\\x1b[32mout\x1b[0m\r\n\
                    \x1b]133;D;0\x1b\\\x1b]133;A\x1b\\$ vim\r\n\
                    \x1b[?1049h\x1b[2;3Hab\x1b7\x1b[1;21Hedge\x1b[3",
                ),
                Step::ReadPrimary,
                Step::Write(b"1mZ\x1b[0m\x1b8Y\x1b[4;23Hzz"),
                Step::ReadPrimary,
                Step::Write(b"w\x1b[?1049l"),
                Step::ReadPrimary,
            ],
        ),
    ];
    let patterns: [&[usize]; 3] = [&[1], &[2, 3, 1], &[7, 1, 4]];
    let mut failures = Vec::new();
    for (name, size, steps) in &scenarios {
        // Engines can encode extra cursor state. Compare the restored
        // screen across engines, retaining exact bytes for each split.
        let restored = |kind| {
            let mut state = run_steps(kind, *size, steps, Split::Whole);
            for (_, bytes) in &mut state.reads {
                let mut target = TerminalScreen::with_engine(
                    TerminalEngineKind::Alacritty,
                    size.0,
                    size.1,
                    size.2,
                );
                target.process_bytes(bytes);
                *bytes = target.export_replay_bytes();
            }
            state
        };
        let reference = restored(TerminalEngineKind::Alacritty);
        for &kind in ENGINES {
            let whole = run_steps(kind, *size, steps, Split::Whole);
            if restored(kind) != reference {
                failures.push(format!(
                    "{kind:?} differs from Alacritty on {name}:\n  alacritty: {reference:?}\n  {kind:?}: {whole:?}"
                ));
            }
            let mut splits: Vec<Split<'_>> = patterns.iter().map(|p| Split::Pattern(p)).collect();
            for (step, write) in steps.iter().enumerate() {
                if let Step::Write(bytes) = write {
                    splits.extend((1..bytes.len()).map(|at| Split::At { step, at }));
                }
            }
            if let Some((split, observed)) = splits
                .into_iter()
                .map(|split| (split, run_steps(kind, *size, steps, split)))
                .find(|(_, observed)| *observed != whole)
            {
                failures.push(format!(
                    "{kind:?} on {name} depends on the split {split:?}:\n  whole: {whole:?}\n  split: {observed:?}"
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Trimming blank trailing cells must never drop an entire wrapped row. A
/// printable cell in that row is what commits the preceding row's autowrap.
#[test]
fn replay_preserves_columns_and_empty_wrapped_continuations() {
    for &kind in ENGINES {
        for (cols, input) in [
            (4, &b"abcdX\r\x1b[K\r\nnext"[..]),
            (4, b"abcd \r\nnext"),
            (4, b"abcdX\r\x1b[K\r\nnext\r\nlast"),
            (4, b"0\r\n1\r\nabcd\x1b[44me\x1b[0m\x1b[K"),
            (4, b"\x1b[?1049habcdef\x1b[?7l"),
            (8, b"\x1b[44m\x1b[K\t\t"),
            (12, b"a\tb\tc"),
            (16, b"a\tb\x1b[4Gf"),
        ] {
            let make_screen = || TerminalScreen::with_engine(kind, 3, cols, 8);
            let mut original = make_screen();
            original.process_bytes(input);
            let mut restored = make_screen();
            restored.process_bytes(&original.export_replay_bytes());
            let text = |s: &TerminalScreen| s.text_lines(0, s.total_text_lines());
            assert_eq!(text(&restored), text(&original), "{kind:?} {input:?}");
            assert_eq!(
                restored.render_snapshot().color_lines,
                original.render_snapshot().color_lines,
                "{kind:?} {input:?}"
            );
            assert_eq!(
                restored.render_snapshot().wrapped_rows,
                original.render_snapshot().wrapped_rows,
                "{kind:?} {input:?}"
            );
            // The application's final wrap mode must also survive the repaint.
            for screen in [&mut original, &mut restored] {
                screen.process_bytes(b"\x1b[3;4Habc");
            }
            assert_eq!(text(&restored), text(&original), "{kind:?} {input:?}");
        }
    }
}

/// HT at the margin must not scroll the last row before the next print.
#[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
#[test]
fn margin_tab_defers_scroll_until_print_even_after_replay() {
    let make_screen = || TerminalScreen::with_engine(TerminalEngineKind::Native, 2, 3, 8);
    for (suffix, expected) in [
        ("X", "top\nabc\nX"),
        ("\tX", "top\nabc\nX"),
        ("\x1b[DZ", "top\naZc"),
        ("\x1b[KX", "top\nabX"),
    ] {
        let mut live = make_screen();
        live.process_bytes(b"top\r\nabc\t");
        let mut restored = make_screen();
        restored.process_bytes(&live.export_replay_bytes());
        for screen in [&mut live, &mut restored] {
            let frame = screen.render_snapshot();
            assert_eq!((frame.cursor_row, frame.cursor_col), (1, 2));
            assert_eq!(&*frame.wrapped_rows, &[false, false]);
            assert_eq!(screen.export_text(0, usize::MAX), "top\nabc");
            screen.process_bytes(suffix.as_bytes());
            assert_eq!(screen.export_text(0, usize::MAX), expected, "{suffix:?}");
        }
    }
}

/// Erasing the wrapped glyph must keep its padding out of copied text
/// without losing the empty continuation row when repainting.
#[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
#[test]
fn erased_wide_wrap_replays_the_empty_row_without_a_trailing_space() {
    for rows in [1, 3] {
        let new = || TerminalScreen::with_engine(TerminalEngineKind::Native, rows, 3, 8);
        for (edit, cleared) in [
            ("\x1b[K", ""),
            ("\x1b[2K", ""),
            ("\x1b[X", ""),
            ("\x1b[?K", ""),
            ("\x1b[44m\x1b[K", "   "),
        ] {
            let mut live = new();
            live.process_bytes("中中\x1b[2D".as_bytes());
            live.render_snapshot();
            live.process_bytes(edit.as_bytes());
            assert_eq!(live.text_lines(0, 2), ["中", cleared], "{rows} {edit:?}");
            live.process_bytes(b"\x1b[m\r\nX");
            let mut restored = new();
            restored.process_bytes(&live.export_replay_bytes());
            for screen in [&mut live, &mut restored] {
                assert_eq!(
                    screen.text_lines(0, 3),
                    ["中", cleared, "X"],
                    "{rows} {edit:?}"
                );
                screen.resize(rows, 7);
                assert_eq!(
                    screen.text_lines(0, 2),
                    [format!("中{cleared}"), "X".into()],
                    "{rows} {edit:?}"
                );
            }
            assert_eq!(
                live.render_snapshot().color_lines,
                restored.render_snapshot().color_lines
            );
        }
    }
}

/// After erasing the first two cells, HT can mark the newly blank
/// continuation. Reveal the tab by writing at its stop after reattach.
#[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
#[test]
fn erased_wide_wrap_preserves_the_next_tab_across_replay() {
    let new = || TerminalScreen::with_engine(TerminalEngineKind::Native, 2, 3, 8);
    let mut live = new();
    live.process_bytes("中中\r\x1b[K\t".as_bytes());
    let mut restored = new();
    restored.process_bytes(&live.export_replay_bytes());
    for screen in [&mut live, &mut restored] {
        screen.process_bytes(b"!");
        assert_eq!(screen.text_lines(0, 2), ["中", "\t !"]);
        screen.resize(2, 8);
        assert_eq!(screen.text_lines(0, 1), ["中\t !"]);
    }
}

/// Seed 301. After EL, the heart starts narrow and releases the previous
/// row's padding before VS16 widens it, even in one buffered write.
#[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
#[test]
fn widening_a_replacement_after_erase_matches_split_reads_and_replay() {
    let input = "\x1b[?2027hx中\r\x1b[K❤\u{fe0f}".as_bytes();
    for rows in [1, 3] {
        let new = || TerminalScreen::with_engine(TerminalEngineKind::Native, rows, 2, 8);
        for at in 0..=input.len() {
            let mut live = new();
            live.process_bytes(&input[..at]);
            live.process_bytes(&input[at..]);
            let mut replayed = new();
            replayed.process_bytes(&live.export_replay_bytes());
            for screen in [&mut live, &mut replayed] {
                assert_eq!(
                    screen.text_lines(0, 2),
                    ["x ", "❤️"],
                    "rows={rows} cut={at}"
                );
                screen.process_bytes(b"!");
                assert_eq!(screen.text_lines(0, 3), ["x ", "❤️", "!"]);
                screen.resize(rows, 8);
                assert_eq!(screen.text_lines(0, 1), ["x ❤️!"]);
            }
        }
    }
}

#[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
#[test]
fn wide_wrap_preserves_an_occupied_margin_and_omits_blank_padding() {
    // xterm 411 retains the 'a' at the margin in seed 25573. Only the
    // empty margin in seed 33803 needs padding before the wrapped pair.
    for (width, input, first, joined) in [
        (4, "xyzab中\x1bM中", "xyza", "xyza中"),
        (4, "ab木\x1b[4G文", "ab木", "ab木文"),
        (4, "\x1b[?2027hab木\x1b[4G⚡", "ab木", "ab木⚡"),
        (5, "\r\n 文AB\x1b[H文文猫猫", "文文", "文文猫猫B"),
    ] {
        let make = || TerminalScreen::with_engine(TerminalEngineKind::Native, 4, width, 20);
        let mut live = make();
        live.process_bytes(input.as_bytes());
        let mut restored = make();
        restored.process_bytes(&live.export_replay_bytes());
        for screen in [&mut live, &mut restored] {
            assert_eq!(screen.text_lines(0, 1)[0], first);
            screen.resize(4, 16);
            assert_eq!(screen.text_lines(0, 1)[0], joined);
        }
    }
}

/// Overwriting a wide glyph also changes the previous row's last cell:
/// it is now an ordinary space needed to keep the replacement on its row.
#[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
#[test]
fn replacing_a_wide_glyph_releases_its_wrap_padding() {
    for rows in [1, 3] {
        for edit in ["ab", "a", "\x1b[2P", "\x1b[@"] {
            let make_screen =
                || TerminalScreen::with_engine(TerminalEngineKind::Native, rows, 6, 8);
            let mut s = make_screen();
            s.process_bytes("ABC猫猫\r".as_bytes());
            s.render_snapshot();
            s.process_bytes(edit.as_bytes());
            let text = |s: &TerminalScreen| s.text_lines(0, s.total_text_lines());
            let before = text(&s);
            assert_eq!(before[0], "ABC猫 ", "rows={rows} edit={edit:?}");
            let mut replayed = make_screen();
            replayed.process_bytes(&s.export_replay_bytes());
            assert_eq!(text(&replayed), before, "rows={rows} edit={edit:?}");
            s.resize(rows, 14);
            replayed.resize(rows, 14);
            assert_eq!(text(&replayed), text(&s), "rows={rows} edit={edit:?}");
        }
    }
}

#[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
#[test]
fn reverse_scroll_discards_the_last_rows_dangling_wrap() {
    for scroll in ["\x1b[T", "\x1b[H\x1bM", "\x1b[H\x1b[L"] {
        let mut s = TerminalScreen::with_engine(TerminalEngineKind::Native, 3, 3, 4);
        s.process_bytes(b"01234 a");
        s.process_bytes(scroll.as_bytes());
        assert_eq!(&*s.render_snapshot().wrapped_rows, &[false, true, false]);
        assert_eq!(s.text_lines(0, 3), ["", "012", "34"]);
    }
}

/// Keep the generator and operation order from the #663 edit sweep. Test
/// every seed, including edits that still disagree with both references.
#[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
#[test]
#[ignore = "release qualification splits 100,000 edit streams at every byte"]
fn native_edit_byte_cuts() {
    const OPS: &[&str] = &[
        "ab",
        "中",
        "\t",
        "\r\n",
        "\x1b[2P",
        "\x1b[@",
        "\x1b[K",
        "\x1b[2D",
        "\x1b[M",
        "\x1b[L",
        "\x1b[2;1H",
        "\x1b[6n",
        "\x1b[?6l",
        "\x1b[2;3r",
    ];
    let mut cuts = 0;
    for seed in 1..=100_000_u64 {
        let mut pick = choices(seed);
        let cols = 2 + (seed % 8) as u16;
        let input = (0..24).map(|_| OPS[pick() % OPS.len()]).collect::<String>();
        let steps = [
            Step::Write(input.as_bytes()),
            Step::ReadPrimary,
            Step::Resize(5, cols / 2),
            Step::Resize(4, cols + 3),
            Step::ReadPrimary,
        ];
        let run = |split| run_steps(TerminalEngineKind::Native, (4, cols, 20), &steps, split);
        let whole = run(Split::Whole);
        for at in 0..=input.len() {
            assert_eq!(
                whole,
                run(Split::At { step: 0, at }),
                "seed={seed} cut={at} {input:?}"
            );
            cuts += 1;
        }
    }
    eprintln!("checked {cuts} byte cuts");
}

/// The #663 Unicode streams mix repeated rows with unrelated glyphs,
/// edits and mode changes. Keep the end probe in a separate write.
#[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
#[test]
#[ignore = "release qualification replays 50,000 Unicode streams"]
fn native_structured_unicode_reads() {
    const OPS: &[&str] = &[
        "ab",
        "中",
        "\t",
        "\r\n",
        "\x1b[2P",
        "\x1b[@",
        "\x1b[K",
        "\x1b[2D",
        "\x1b[?2027l",
        "\x1b[?2027h",
        "\x1b[31m",
        "\x1b[m",
        "👩🏿‍🦯",
        "👩🏿‍🚀",
        "👩‍⚕️",
        "👩‍⚕️\u{301}",
        "🇵🇱",
        "🏳️‍🌈",
        "❤️‍🔥",
        "👨‍👨‍👧‍👦",
        "한글",
        "あいう",
        "Привет",
        "Ω",
        "╌",
        "\u{483}",
        "\u{3099}",
        "e\u{301}",
        "가\u{11a8}",
        "✈️",
        "❤︎",
    ];
    const ROWS: &[&str] = &[
        "Привет カナ",
        "Żółć",
        "한글",
        "ΩΣΞЯ",
        "╌─│",
        "abc 😀",
        "👨‍👨‍👧‍👦 👩🏿‍🦯 👨‍👨‍👧‍👦 👩🏿‍🦯 ",
        "漢字",
        "👩‍⚕️ 👩‍⚕️ ",
        "a❤️‍🔥 🏳️‍🌈 ",
        "😀🦀🐘🐱",
        "a\u{ad}",
    ];
    for seed in 1..=50_000_u64 {
        let mut pick = choices(seed);
        let cols = 1 + (seed % 60) as u16;
        let mut input = String::from("\x1b[?2027h");
        let repeated = ROWS[pick() % ROWS.len()];
        for i in 0..44 {
            input.push_str(if i < 36 {
                repeated
            } else {
                ROWS[pick() % ROWS.len()]
            });
            input.push_str("\r\n");
        }
        for _ in 0..32 {
            input.push_str(OPS[pick() % OPS.len()]);
        }
        let steps = [
            Step::Write(input.as_bytes()),
            Step::Write(b"\x1b[2b\x1b[6n!"),
            Step::ReadPrimary,
            Step::Resize(4, (cols / 2).max(1)),
            Step::Resize(5, cols + 3),
            Step::ReadPrimary,
        ];
        let run = |split| run_steps(TerminalEngineKind::Native, (5, cols, 34), &steps, split);
        let chunk = 1 + pick() % 18;
        assert_eq!(
            run(Split::Whole),
            run(Split::Pattern(&[chunk])),
            "seed={seed} chunk={chunk}"
        );
    }
}

fn choices(mut state: u64) -> impl FnMut() -> usize {
    move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 32) as usize
    }
}

/// Chunk sizes depend on PTY scheduling. Exercise interactions between edits,
/// UTF-8, resizes and the host inspecting the primary grid partway through.
#[test]
fn generated_edits_survive_bytewise_ingestion() {
    const OPS: &[&str] = &[
        "abc",
        "01234",
        "中",
        "🦀",
        "e\u{301}",
        "\r\n",
        " ",
        "\t",
        "\x08",
        "\x1b[2;1H",
        "\x1b[1G",
        "\x1b[3D",
        "\x1b[@",
        "\x1b[2P",
        "\x1b[X",
        "\x1b[K",
        "\x1b[M",
        "\x1b[L",
        "\x1b[31m",
        "\x1b[0m",
        "\x1b[6n",
        "\x1b]2;東京\x07",
        "\x1b]8;;https://example.test/\x1b\\",
        "\x1b]8;;\x1b\\",
    ];
    for seed in 1..=48_u64 {
        let mut pick = choices(seed);
        let mut block = || (0..16).map(|_| OPS[pick() % OPS.len()]).collect::<String>();
        let (first, last) = (block(), block());
        let size = (4, 2 + (seed % 11) as u16, 8);
        let steps = [
            Step::Write(first.as_bytes()),
            Step::ReadPrimary,
            Step::Resize(3, 2 + (seed % 5) as u16),
            Step::Write(last.as_bytes()),
            Step::ReadPrimary,
        ];
        for &kind in ENGINES {
            assert_eq!(
                run_steps(kind, size, &steps, Split::Whole),
                run_steps(kind, size, &steps, Split::Pattern(&[1])),
                "{kind:?} seed={seed} {first:?} {last:?}",
            );
        }
    }
}

#[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
#[test]
fn clipping_or_moving_a_wide_continuation_does_not_shift_replay() {
    for (prefix, edit, rows, cols) in [
        ("", "\x1b[M", 3, 4),
        ("", "\x1b[H", 1, 4),
        ("\x1b[?1049h", "", 3, 8),
    ] {
        let kind = TerminalEngineKind::Native;
        let mut original = TerminalScreen::with_engine(kind, 3, 4, 8);
        original.process_bytes(format!("{prefix}abc中{edit}").as_bytes());
        original.resize(rows, cols);
        let mut restored = TerminalScreen::with_engine(kind, rows, cols, 8);
        restored.process_bytes(&original.export_replay_bytes());
        let text = |s: &TerminalScreen| s.text_lines(0, s.total_text_lines());
        assert_eq!(text(&restored), text(&original));
        assert_eq!(
            restored.render_snapshot().wrapped_rows,
            original.render_snapshot().wrapped_rows,
        );
    }
}

#[test]
fn inserting_a_wrapped_wide_glyph_keeps_its_padding() {
    for &kind in ENGINES {
        let mut s = TerminalScreen::with_engine(kind, 3, 3, 8);
        s.process_bytes("\x1b[4h猫猫".as_bytes());
        assert_eq!(s.text_lines(0, 3), ["猫", "猫", ""], "{kind:?}");

        // IRM shifts the original row, not the row a wide glyph wraps to.
        let mut s = TerminalScreen::with_engine(kind, 3, 6, 8);
        s.process_bytes("\x1b[4h\x1b[2;1Hxyz\x1b[1;6H猫".as_bytes());
        assert_eq!(s.text_lines(0, 3), ["     ", "猫z", ""], "{kind:?}");
    }
}

#[cfg(feature = "terminal-native")]
#[test]
fn overwriting_the_margin_detaches_the_old_wrap_before_resize() {
    for (edit, first) in [
        ("\x1b[4h\x1b[1;4HX", "abcX"),
        ("\x1b[4h\x1b[1;3H猫", "ab猫"),
        ("\x1b[1;2HXYZ", "aXYZ"),
    ] {
        for kind in [TerminalEngineKind::Alacritty, TerminalEngineKind::Native] {
            let mut s = TerminalScreen::with_engine(kind, 3, 4, 8);
            s.process_bytes(b"abcdefgh");
            assert!(s.render_snapshot().wrapped_rows[0]);
            s.process_bytes(edit.as_bytes());
            assert!(!s.render_snapshot().wrapped_rows[0], "{kind:?}: {edit:?}");
            s.resize(3, 8);
            assert_eq!(
                s.text_lines(0, 3),
                [first, "efgh", ""],
                "{kind:?}: {edit:?}"
            );
        }
    }
}

/// Large reads may bypass live cells. Small reads force the ordinary parser,
/// including for the entire history consumed during replay and reflow.
#[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
#[test]
fn native_log_batches_preserve_parser_state_history_and_eviction() {
    let mut log = String::new();
    for i in 0..180 {
        log.push_str(&format!("{i:04}   width  \r\n\r\nshort\r\n"));
    }
    log.push_str("  \r\n\x1b[3b\x1b[6n\x1b[0m\x1b\\end");
    for &(rows, cols, limit) in &[(1, 1, 0), (3, 5, 1), (7, 14, 53), (23, 8, 2000)] {
        for prefix in [
            "",
            "中",
            "\x1b[31m",
            "\x1b[?7l",
            "\x1b[4h",
            "\x1b[2;3r",
            "\x1b(0",
            "\x1b[?1049h",
            "\x1b]2;",
            "\x1bPq",
            "\x1b[",
            "\x1b[?2026",
        ] {
            let run = |size| {
                let mut screen =
                    TerminalScreen::with_engine(TerminalEngineKind::Native, rows, cols, limit);
                screen.process_bytes(b"old\r\n".repeat(30).as_slice());
                screen.set_scrollback(3);
                screen.process_bytes(prefix.as_bytes());
                for part in log.as_bytes().chunks(size) {
                    screen.process_bytes(part);
                }
                let replies = screen.drain_responses();
                let before = observe_screen(&mut screen, replies);
                let replay = screen.export_replay_bytes();
                screen.resize(rows, cols + 3);
                (before, replay, observe_screen(&mut screen, Vec::new()))
            };
            assert_eq!(run(log.len()), run(117), "{rows}x{cols} / {prefix:?}");
        }
    }
}

#[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
#[test]
fn archived_bulk_rows_reflect_subsequent_edits_and_resizes() {
    let run = |size| {
        let mut screen = TerminalScreen::with_engine(TerminalEngineKind::Native, 5, 14, 128);
        for width in [14, 20, 7] {
            for part in b"line 1234567\r\n".repeat(60).chunks(size) {
                screen.process_bytes(part);
            }
            screen.process_bytes("\x1b[2;3H\x1b[31m界\x1b[m\x1b[3;4H\x1b[K\x1b[5;1H".as_bytes());
            screen.resize(5, width);
            screen.process_bytes(b"\r\n".repeat(6).as_slice());
        }
        screen.export_replay_bytes()
    };
    assert_eq!(run(2048), run(24));
}

#[test]
fn backtab_from_a_pending_wrap_advances_without_joining_the_lines() {
    for &kind in ENGINES {
        for (movement, wrapped) in [
            ("\x1b[Z", false),
            ("\x1b[2Z", false),
            ("\x1b[Z\x1b[I", true),
        ] {
            let mut s = TerminalScreen::with_engine(kind, 3, 6, 4);
            s.process_bytes(b"xyz123");
            s.process_bytes(movement.as_bytes());
            s.process_bytes(b"q");
            assert_eq!(s.text_lines(0, 3), ["xyz123", "q", ""], "{kind:?}");
            assert_eq!(
                s.render_snapshot().wrapped_rows[0],
                wrapped,
                "{kind:?} {movement:?}"
            );
        }
    }
}

#[test]
fn saved_and_alternate_cursors_keep_the_deferred_backtab_advance() {
    for &kind in ENGINES {
        for transfer in ["\x1b7\x1b[1;3H\x1b8", "\x1b[?1049h"] {
            let mut s = TerminalScreen::with_engine(kind, 4, 4, 8);
            s.process_bytes(b"abcd\x1b[Z");
            s.process_bytes(transfer.as_bytes());
            s.process_bytes(b"q");
            let snapshot = s.render_snapshot();
            assert_eq!(snapshot.cursor_row, 1, "{kind:?} {transfer:?}");
            assert_eq!(s.text_lines(1, 2), ["q"]);
        }
    }
}

#[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
#[test]
fn wide_edits_erase_split_pairs_with_the_active_background() {
    let kind = TerminalEngineKind::Native;
    let snapshot = |input: &str| {
        let mut s = TerminalScreen::with_engine(kind, 2, 6, 8);
        s.process_bytes(input.as_bytes());
        s.render_snapshot()
    };
    for (input, expected) in [
        (
            "猫狗9\x1b[2G\x1b[44m\x1b[2P",
            "\x1b[44m  \x1b[m9 \x1b[44m  ",
        ),
        ("猫狗9\x1b[2G\x1b[44m\x1b[@", "\x1b[44m   \x1b[m狗9"),
        (
            "猫狗9\x1b[1G\x1b[44m\x1b[3@",
            "\x1b[44m   \x1b[m猫\x1b[44m ",
        ),
        ("中\r\x1b[44ma", "\x1b[44ma "),
        ("中\x1b[2G\x1b[44ma", "\x1b[44m a"),
    ] {
        let got = snapshot(input);
        assert_eq!(got.color_lines, snapshot(expected).color_lines, "{input:?}");
    }
}

#[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
#[test]
fn oversized_delete_preserves_the_prefix_including_tab_markers() {
    let mut s = TerminalScreen::with_engine(TerminalEngineKind::Native, 2, 6, 8);
    s.process_bytes(b"a\tz\x1b[9999P");
    assert_eq!(s.text_lines(0, 1), ["a"]);
    let mut restored = TerminalScreen::with_engine(TerminalEngineKind::Native, 2, 6, 8);
    restored.process_bytes(&s.export_replay_bytes());
    assert_eq!(
        restored.render_snapshot().color_lines,
        s.render_snapshot().color_lines
    );
    restored.process_bytes(b"\x1b[6Gb");
    assert_eq!(restored.text_lines(0, 1), ["a\t   b"]);
    s.process_bytes(b"\x1b[6Gb");
    assert_eq!(s.text_lines(0, 1), ["a\t   b"]);
}

#[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
#[test]
fn scrolling_a_region_keeps_only_continuations_that_moved_together() {
    let kind = TerminalEngineKind::Native;
    for (scroll, expected) in [
        (b'S', ["abcd", "ijkl", "", "mn"]),
        (b'T', ["abcd", "", "efgh", "mn"]),
    ] {
        let mut s = TerminalScreen::with_engine(kind, 4, 4, 8);
        s.process_bytes(b"abcdefghijklmn\x1b[2;3r\x1b[");
        s.process_bytes(&[scroll]);
        assert_eq!(&*s.render_snapshot().wrapped_rows, &[false; 4]);
        s.resize(4, 8);
        assert_eq!(s.text_lines(0, 4), expected);
    }
    // A scroll caused by autowrap creates a fresh continuation inside
    // the same region. Widening must rejoin that pair.
    let mut s = TerminalScreen::with_engine(kind, 4, 4, 8);
    s.process_bytes(b"\x1b[2;3r\x1b[2;1Habcdefghijkl");
    assert_eq!(
        &*s.render_snapshot().wrapped_rows,
        &[false, true, false, false]
    );
    s.resize(4, 8);
    assert_eq!(s.text_lines(1, 2), ["efghijkl"]);

    let mut s = TerminalScreen::with_engine(kind, 3, 4, 8);
    s.process_bytes(b"abc efghijklm\x1b[T");
    assert_eq!(s.text_lines(0, 4), ["abc", "", "efgh", "ijkl"]);
}

#[test]
fn streaming_at_the_bottom_margin_preserves_the_wrapped_header() {
    for &kind in ENGINES {
        for input in [
            b"\x1b[2;3rabc defghijkl".as_slice(),
            b"\x1b[2;3rabc defg\r\n\r\n",
        ] {
            let mut s = TerminalScreen::with_engine(kind, 4, 4, 8);
            s.process_bytes(input);
            assert_eq!(s.text_lines(0, 1), ["abc "], "{kind:?}: {input:?}");
            assert!(s.render_snapshot().wrapped_rows[0], "{kind:?}: {input:?}");
        }
    }
}

// Unstyled prints keep a row's plain text until another edit. Overwrites,
// gaps, styles, erases, tabs and wide glyphs must all archive as cells do.
#[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
#[test]
fn plain_rows_archive_like_cells_across_small_reads() {
    let mut log = String::new();
    for i in 0..40 {
        log.push_str(&format!("row {i:02} plain text\r\n"));
        log.push_str("abcdefgh\rXY\x1b[5Cgap\r\n");
        log.push_str("plain \x1b[32mgreen\x1b[m tail\r\n");
        log.push_str("\x1b[44m\x1b[K\x1b[mafter blue erase\r\n");
        log.push_str("a\tb\tc\r\n");
        log.push_str("ascii 界 then more\r\n");
        log.push_str("long line that wraps past the edge of the grid\r\n");
        log.push_str("over\x1b[2Dwrite\x1b[1K\r\n");
    }
    let size = (6, 16, 400);
    let reference = observe(TerminalEngineKind::Alacritty, &[log.as_bytes()], size);
    for read in [1, 7, 64, log.len()] {
        let chunks: Vec<_> = log.as_bytes().chunks(read).collect();
        let actual = observe(TerminalEngineKind::Native, &chunks, size);
        assert_eq!(actual, reference, "read size {read}");
    }
}
