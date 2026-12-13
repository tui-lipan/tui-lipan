//! Run with scripts/check-editor-work. Keep both cases in one test because
//! the allocation counter covers the entire benchmark process.
#![cfg(all(test, feature = "syntax-syntect"))]

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use tui_lipan::TestBackend;
use tui_lipan::prelude::*;

struct CountingAllocator;

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;
static BYTES: AtomicUsize = AtomicUsize::new(0);

// SAFETY: All operations and their arguments are forwarded unchanged to
// System. The counter neither allocates nor panics.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        BYTES.fetch_add(layout.size(), Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        BYTES.fetch_add(layout.size(), Ordering::Relaxed);
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        BYTES.fetch_add(size, Ordering::Relaxed);
        unsafe { System.realloc(ptr, layout, size) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[derive(Clone, PartialEq)]
struct Revision {
    value: Arc<str>,
    cursor: usize,
}

enum Editor {
    Rust,
    Wrapped,
}

impl Component for Editor {
    type Properties = Revision;
    type State = Revision;
    type Message = Revision;

    fn create_state(&self, props: &Revision) -> Revision {
        props.clone()
    }

    fn update(&mut self, msg: Revision, ctx: &mut Context<Self>) -> Update {
        ctx.state = msg;
        Update::render()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let area = TextArea::new(ctx.state.value.clone())
            .cursor(ctx.state.cursor)
            .line_numbers(true);
        match self {
            Editor::Rust => area
                .wrap(false)
                .language("rs")
                .color_strategy(SyntectStrategy::default()),
            Editor::Wrapped => area.wrap(true),
        }
        .into()
    }
}

fn measure(
    editor: Editor,
    mut revisions: impl Iterator<Item = Revision>,
    expected: &str,
) -> serde_json::Value {
    let mut backend = TestBackend::new_with_props(editor, revisions.next().unwrap());
    assert!(backend.dispatch(revisions.next().unwrap()).unwrap());
    let mut samples = Vec::new();
    for revision in revisions {
        let start = Instant::now();
        let before = BYTES.load(Ordering::Relaxed);
        assert!(backend.dispatch(revision).unwrap());
        let bytes = BYTES.load(Ordering::Relaxed).wrapping_sub(before);
        samples.push((bytes, start.elapsed().as_micros()));
    }
    let rows = backend.capture_frame().to_fixed_grid_lines();
    assert!(rows.iter().any(|row| row.contains(expected)), "{rows:?}");
    let middle = samples.len() / 2;
    samples.sort_unstable_by_key(|s| s.0);
    let bytes = samples[middle].0;
    samples.sort_unstable_by_key(|s| s.1);
    serde_json::json!({"bytes": bytes, "us": samples[middle].1})
}

#[test]
fn editor_work() {
    // Change one comment in the middle of the file. Every revision must
    // be unique to avoid hits in the whole-document highlight cache.
    let half = "fn next(n: usize) -> usize { n.saturating_add(1) }\n".repeat(256);
    let edits = (0..11).map(|i| {
        let comment = format!("// revision {i}");
        Revision {
            value: format!("{half}{comment}\n{half}").into(),
            cursor: half.len() + comment.len(),
        }
    });
    let syntax = measure(Editor::Rust, edits, "revision 10");

    // Move between distinct hard breaks on wrapped lines with room for
    // the caret. Preserve the same allocation for the entire document.
    let paragraph = "A long paragraph with mixed 中文 text that wraps across two rows in an editor at 80 columns.";
    let value: Arc<str> = (0..1024)
        .map(|i| format!("{paragraph} End {i}\n"))
        .collect::<String>()
        .into();
    let moves = value
        .match_indices('\n')
        .step_by(50)
        .take(11)
        .map(|(cursor, _)| Revision {
            value: value.clone(),
            cursor,
        });
    let wrapped = measure(Editor::Wrapped, moves, "End 500");
    let result = serde_json::json!({"syntax_edit": syntax, "wrapped_end": wrapped});
    println!("{result}");
    if let Some(path) = std::env::var_os("EDITOR_WORK_RESULT") {
        std::fs::write(path, result.to_string()).unwrap();
    }
}
