use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Value, json};
use tui_lipan::prelude::TerminalScreen;
use tui_lipan::{CapturedFrame, CellModifiers, Color, TerminalRenderSnapshot};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Fixture {
    rows: u16,
    cols: u16,
    scrollback: usize,
    description: String,
    source: String,
    #[serde(default)]
    ops: Vec<Operation>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Operation {
    Write { bytes: [usize; 2] },
    Resize { rows: u16, cols: u16 },
    Scroll { delta: i64 },
    Dump,
}

fn attributes(modifiers: &CellModifiers) -> Vec<String> {
    let mut attrs: Vec<_> = [
        (modifiers.bold, "bold"),
        (modifiers.dim, "dim"),
        (modifiers.italic, "italic"),
        (modifiers.reverse, "reverse"),
        (modifiers.strikethrough, "strikethrough"),
    ]
    .into_iter()
    .filter(|(set, _)| *set)
    .map(|(_, name)| name.to_owned())
    .collect();
    if let Some(underline) = modifiers.underline {
        attrs.push(format!("underline:{underline:?}"));
    }
    attrs
}

fn row(frame: &CapturedFrame, snapshot: &TerminalRenderSnapshot, index: usize) -> Value {
    let cells = frame.row(index as u16);
    let text = cells
        .iter()
        .map(|cell| cell.symbol.as_str())
        .collect::<String>();
    let mut value = json!({"text": text.trim_end_matches(' ')});
    let extra_cells: Vec<_> = cells
        .iter()
        .enumerate()
        .filter(|(_, cell)| cell.symbol.chars().count() != 1)
        .map(|(col, cell)| json!([col, cell.symbol]))
        .collect();
    let styles: Vec<_> = frame
        .row_runs(index as u16)
        .iter()
        .filter_map(|run| {
            let mut style = serde_json::Map::new();
            for (key, color) in [
                ("fg", run.fg),
                ("bg", run.bg),
                ("underline_color", run.underline_color),
            ] {
                if color != Color::Reset {
                    style.insert(key.into(), json!(format!("{color:?}")));
                }
            }
            let attrs = attributes(&run.modifiers);
            if !attrs.is_empty() {
                style.insert("attrs".into(), json!(attrs));
            }
            if style.is_empty() {
                return None;
            }
            style.insert("col".into(), json!(run.x));
            style.insert("width".into(), json!(run.width));
            Some(Value::Object(style))
        })
        .collect();
    let links: Vec<_> = snapshot
        .hyperlinks
        .iter()
        .filter(|link| link.row == index)
        .map(|link| json!({"uri": link.uri.as_ref(), "start": link.start_col, "end": link.end_col}))
        .collect();
    for (key, entries) in [("cells", extra_cells), ("styles", styles), ("links", links)] {
        if !entries.is_empty() {
            value[key] = json!(entries);
        }
    }
    if snapshot.wrapped_rows.get(index).copied().unwrap_or(false) {
        value["wrapped"] = json!(true);
    }
    value
}

fn dump(
    screen: &mut TerminalScreen,
    responses: &mut Vec<Vec<u8>>,
    clipboard: &mut Vec<String>,
) -> Value {
    responses.extend(screen.drain_responses());
    clipboard.extend(
        screen
            .drain_clipboard_events()
            .iter()
            .map(|event| format!("{event:?}")),
    );
    let offset = screen.scrollback_offset();
    screen.set_scrollback(0);
    let live = screen.render_snapshot();
    let history = screen.total_scrollback_rows();
    let mut rows = Vec::new();
    for off in (1..=history).rev() {
        screen.set_scrollback(off);
        let snapshot = screen.render_snapshot();
        rows.push(row(&screen.capture_frame(), &snapshot, 0));
    }
    screen.set_scrollback(0);
    let frame = screen.capture_frame();
    for index in 0..usize::from(frame.height) {
        rows.push(row(&frame, &live, index));
    }
    while rows.last() == Some(&json!({"text": ""})) {
        rows.pop();
    }
    screen.set_scrollback(offset);
    json!({"size": [frame.width, frame.height], "rows": rows, "history_rows": history, "scroll_offset": offset,
        "cursor": {"row": live.cursor_row, "col": live.cursor_col, "visible": live.cursor_visible,
                   "shape": format!("{:?}", live.cursor_shape), "blinking": live.cursor_blinking},
        "title": screen.title(), "alternate": screen.is_alternate_screen(),
        "key_modes": format!("{:?}", screen.key_modes()), "mouse_mode": format!("{:?}", screen.mouse_mode()),
        "semantic": format!("{:?}", screen.semantic_state()), "marks": format!("{:?}", screen.semantic_marks()),
        "status": format!("{:?}", screen.program_status_snapshot()), "responses": responses,
        "clipboard": clipboard, "bells": screen.bell_count()})
}

enum Delivery {
    Whole,
    Seeded(u64),
    Cut(usize),
}

fn run(fixture: &Fixture, bytes: &[u8], mut delivery: Delivery) -> Value {
    let mut screen = TerminalScreen::new(fixture.rows, fixture.cols, fixture.scrollback);
    screen.set_program_status_enabled(true);
    screen.set_xtversion_enabled(true);
    screen.set_terminal_identity("terminal-corpus");
    let mut responses = Vec::new();
    let mut clipboard = Vec::new();
    let mut dumps = Vec::new();
    let ops = if fixture.ops.is_empty() {
        vec![
            Operation::Write {
                bytes: [0, bytes.len()],
            },
            Operation::Dump,
        ]
    } else {
        // Borrow explicit operations without cloning them.
        Vec::new()
    };
    let ops = if fixture.ops.is_empty() {
        &ops
    } else {
        &fixture.ops
    };
    for op in ops {
        match *op {
            Operation::Write {
                bytes: [start, end],
            } => {
                assert!(
                    start <= end && end <= bytes.len(),
                    "invalid write range {start}..{end}"
                );
                match &mut delivery {
                    Delivery::Seeded(rng) => feed_pieces(&mut screen, &bytes[start..end], rng),
                    Delivery::Cut(at) if (start..=end).contains(at) => {
                        screen.process_bytes(&bytes[start..*at]);
                        screen.process_bytes(&bytes[*at..end]);
                    }
                    _ => {
                        screen.process_bytes(&bytes[start..end]);
                    }
                }
            }
            Operation::Resize { rows, cols } => screen.resize(rows, cols),
            Operation::Scroll { delta } => screen.set_scrollback(
                screen
                    .scrollback_offset()
                    .saturating_add_signed(delta as isize),
            ),
            Operation::Dump => dumps.push(dump(&mut screen, &mut responses, &mut clipboard)),
        }
    }
    assert!(!dumps.is_empty(), "fixture must contain a dump operation");
    json!({"dumps": dumps})
}

fn feed_pieces(screen: &mut TerminalScreen, bytes: &[u8], rng: &mut u64) {
    let mut pos = 0;
    while pos < bytes.len() {
        *rng ^= *rng << 13;
        *rng ^= *rng >> 7;
        *rng ^= *rng << 17;
        let n = 1 + (*rng as usize % 17);
        let next = bytes.len().min(pos.saturating_add(n));
        screen.process_bytes(&bytes[pos..next]);
        pos = next;
    }
}

fn fixtures() -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/terminal-corpus");
    let mut paths: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "toml"))
        .collect();
    paths.sort();
    assert!(!paths.is_empty());
    paths
}

fn first_difference<'a>(left: &'a Value, right: &'a Value, path: &str) -> Option<String> {
    match (left, right) {
        (Value::Object(a), Value::Object(b)) if a.keys().eq(b.keys()) => a
            .iter()
            .find_map(|(key, value)| first_difference(value, &b[key], &format!("{path}/{key}"))),
        (Value::Array(a), Value::Array(b)) if a.len() == b.len() => a
            .iter()
            .zip(b)
            .enumerate()
            .find_map(|(index, (a, b))| first_difference(a, b, &format!("{path}/{index}"))),
        _ if left == right => None,
        _ => Some(format!("{path}: {left} != {right}")),
    }
}

fn load_fixture(path: &Path) -> Fixture {
    let fixture: Fixture = toml::from_str(&fs::read_to_string(path).unwrap()).unwrap();
    assert!(fixture.rows > 0 && fixture.cols > 0, "{}", path.display());
    assert!(!fixture.description.trim().is_empty(), "{}", path.display());
    assert!(!fixture.source.trim().is_empty(), "{}", path.display());
    fixture
}

fn check_golden(path: &Path, expected: &Value) -> Result<(), String> {
    let golden = path.with_extension("native.json");
    let formatted = format!("{}\n", serde_json::to_string_pretty(expected).unwrap());
    if std::env::var_os("TUI_LIPAN_BLESS_TERMINAL_CORPUS").is_some() {
        fs::write(&golden, formatted).unwrap();
    } else if fs::read_to_string(&golden).unwrap() != formatted {
        return Err(format!("golden mismatch: {}", golden.display()));
    }
    Ok(())
}

fn check_fixture(path: &Path, failures: &mut Vec<String>) {
    let fixture = load_fixture(path);
    let bytes = fs::read(path.with_extension("vt")).unwrap();
    let expected = run(&fixture, &bytes, Delivery::Whole);
    if let Err(failure) = check_golden(path, &expected) {
        failures.push(failure);
    }
    // Seed 38 splits the first é in utf8-split.vt. The following space must survive.
    for seed in [1, 38, 0x1234_5678, 0xdead_beef] {
        let actual = run(&fixture, &bytes, Delivery::Seeded(seed));
        if let Some(diff) = first_difference(&expected, &actual, "") {
            failures.push(format!("{} seed {seed}: {diff}", path.display()));
        }
    }
}

#[test]
fn terminal_corpus_native() {
    let mut failures = Vec::new();
    for path in fixtures() {
        check_fixture(&path, &mut failures);
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn compact_dump_keeps_styled_blank_rows_and_complex_cells() {
    let mut screen = TerminalScreen::new(3, 8, 0);
    screen.process_bytes("e\u{301}字".as_bytes());
    let capture = dump(&mut screen, &mut Vec::new(), &mut Vec::new());
    assert_eq!(capture["rows"].as_array().unwrap().len(), 1);
    assert_eq!(
        capture["rows"][0]["cells"],
        json!([[0, "e\u{301}"], [2, ""]])
    );
    screen.process_bytes(b"\x1b[3;1H\x1b[41m ");
    let styled = dump(&mut screen, &mut Vec::new(), &mut Vec::new());
    assert_eq!(styled["rows"].as_array().unwrap().len(), 3);
    assert_eq!(styled["rows"][2]["text"], "");
    assert_eq!(styled["rows"][2]["styles"][0]["width"], 1);
}

#[test]
#[ignore = "release qualification replays every recording at every byte offset"]
fn terminal_corpus_native_byte_cuts() {
    let mut cuts = 0;
    for path in fixtures() {
        let fixture = load_fixture(&path);
        let bytes = fs::read(path.with_extension("vt")).unwrap();
        let whole = run(&fixture, &bytes, Delivery::Whole);
        for at in 0..=bytes.len() {
            let split = run(&fixture, &bytes, Delivery::Cut(at));
            if split != whole {
                let diff = first_difference(&whole, &split, "").unwrap();
                panic!("{} cut at {at}: {diff}", path.display());
            }
            cuts += 1;
        }
    }
    eprintln!("checked {cuts} byte cuts");
}
