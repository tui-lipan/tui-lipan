//! A process-wide heap counter needs its own test binary. Track live bytes,
//! including the terminal's row pool, independently of allocator RSS policies.
#![cfg(all(feature = "terminal", not(target_arch = "wasm32")))]

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use tui_lipan::TerminalScreen;

struct Heap;
#[global_allocator]
static HEAP: Heap = Heap;
static LIVE: AtomicUsize = AtomicUsize::new(0);

// SAFETY: System owns every allocation. The counter does not allocate or
// panic, and pointers and layouts are forwarded unchanged.
unsafe impl GlobalAlloc for Heap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            LIVE.fetch_add(layout.size(), Ordering::Relaxed);
        }
        p
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
        unsafe {
            System.dealloc(ptr, layout);
        }
    }
}

#[test]
fn styled_scrollback_stays_compact_through_readback_and_resize() {
    const DEPTH: usize = 5000;
    let start = LIVE.load(Ordering::Relaxed);
    let mut screen = TerminalScreen::new(24, 120, DEPTH);
    for i in 0..DEPTH + 24 {
        screen.process_bytes(
            format!("\x1b[32m✓\x1b[0m task {i:04} \x1b[36mtests::hosted::pane_updates\x1b[0m\r\n")
                .as_bytes(),
        );
    }
    // A dense 5,000 × 120 history alone costs over 13 MiB on 64-bit.
    // Allow ample room for the live grid, cache and optional features.
    let check = || {
        let bytes = LIVE.load(Ordering::Relaxed).saturating_sub(start);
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
