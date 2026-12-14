//! A heap counter needs its own test binary. Track live and peak bytes,
//! including the terminal's row pool, independently of allocator RSS policies.
//! Counters are per thread so parallel tests do not see each other.
#![cfg(all(feature = "terminal-core", not(target_arch = "wasm32")))]

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use tui_lipan::TerminalScreen;

struct Heap;
#[global_allocator]
static HEAP: Heap = Heap;

thread_local! {
    static LIVE: Cell<usize> = const { Cell::new(0) };
    static PEAK: Cell<usize> = const { Cell::new(0) };
}

// SAFETY: System owns every allocation. The counters are const-initialized
// thread locals that do not allocate or panic, and pointers and layouts are
// forwarded unchanged.
unsafe impl GlobalAlloc for Heap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            let _ = LIVE.try_with(|live| {
                let bytes = live.get().wrapping_add(layout.size());
                live.set(bytes);
                let _ = PEAK.try_with(|peak| peak.set(peak.get().max(bytes)));
            });
        }
        p
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        let _ = LIVE.try_with(|live| live.set(live.get().wrapping_sub(layout.size())));
        unsafe {
            System.dealloc(ptr, layout);
        }
    }
}

fn live() -> usize {
    LIVE.with(Cell::get)
}

/// Bytes allocated on this thread beyond `start` at the highest point of `run`.
fn peak_during(run: impl FnOnce()) -> usize {
    let start = live();
    PEAK.with(|peak| peak.set(start));
    run();
    PEAK.with(Cell::get).wrapping_sub(start)
}

const DEPTH: usize = 5000;

fn filled_screen() -> TerminalScreen {
    let mut screen = TerminalScreen::new(24, 120, DEPTH);
    for i in 0..DEPTH + 24 {
        screen.process_bytes(
            format!("\x1b[32m✓\x1b[0m task {i:04} \x1b[36mtests::hosted::pane_updates\x1b[0m\r\n")
                .as_bytes(),
        );
    }
    screen
}

#[test]
fn styled_scrollback_stays_compact_through_readback_and_resize() {
    let start = live();
    let mut screen = filled_screen();
    // A dense 5,000 × 120 history alone costs over 13 MiB on 64-bit.
    // Allow ample room for the live grid, cache and optional features.
    let check = || {
        let bytes = live().wrapping_sub(start);
        assert!(bytes < 8 * 1024 * 1024, "retained {bytes} bytes");
    };
    check();
    assert_eq!(screen.total_scrollback_rows(), DEPTH);
    let text = screen.export_text(0, DEPTH);
    assert!(text.starts_with("✓ task 0001 tests::hosted::pane_updates"));
    assert!(text.contains("✓ task 5000 tests::hosted::pane_updates"));
    screen.set_scrollback(DEPTH);
    screen.resize(24, 90);
    assert_eq!(screen.export_text(0, DEPTH), text);
    assert_eq!(screen.scrollback_offset(), DEPTH);
    check();
}

#[test]
fn height_resize_with_active_prompt_keeps_history_compact() {
    let mut screen = filled_screen();
    screen.process_bytes(b"\x1b]133;A\x07$ \x1b]133;B\x07ls -la");
    for rows in [16, 24, 12] {
        // Rebuilding the dense history would need over 13 MiB.
        let peak = peak_during(|| screen.resize(rows, 120));
        assert!(
            peak < 2 * 1024 * 1024,
            "resize to {rows} rows peaked at {peak} bytes"
        );
        // Only the active prompt row is erased for the shell's redraw.
        let line = screen.total_scrollback_rows() + screen.render_snapshot().cursor_row as usize;
        assert_eq!(
            screen.text_lines(line - 1, line + 1),
            ["✓ task 5023 tests::hosted::pane_updates", ""]
        );
        // Readline redraws in place without a new OSC 133;A.
        screen.process_bytes(b"\r$ ls -la");
        assert_eq!(screen.text_lines(line, line + 1), ["$ ls -la"]);
    }
}

#[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
#[test]
fn distinct_wide_rows_stay_compact_after_reflow() {
    // A row of 56 double-width glyphs has just one style. Alternating
    // styles for the lead and spacer would cost over 9 MiB on 64-bit.
    const ROWS: usize = 4096;
    let start = live();
    let mut screen =
        TerminalScreen::with_engine(tui_lipan::TerminalEngineKind::Native, 24, 120, ROWS * 2);
    for row in 0..ROWS {
        let line: String = (0..56)
            .map(|col| char::from_u32(0x4e00 + (row * 97 + col * 313) as u32 % 0x5000).unwrap())
            .collect();
        screen.process_bytes(line.as_bytes());
        screen.process_bytes(b"\r\n");
    }
    let check = || {
        let retained = live().wrapping_sub(start);
        assert!(retained < 6 * 1024 * 1024, "retained {retained} bytes");
    };
    check();
    let text = screen.export_text(0, screen.total_text_lines());
    assert_eq!(text.lines().count(), ROWS);
    assert!(!text.contains('\0'));
    // A glyph straddles the right margin on every row.
    screen.resize(24, 105);
    screen.resize(24, 120);
    assert_eq!(screen.export_text(0, screen.total_text_lines()), text);
    drop(text);
    check();
}
