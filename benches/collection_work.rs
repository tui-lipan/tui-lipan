//! Work per update at two data sizes with the same viewport.
#![cfg(test)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use tui_lipan::LogBuffer;
use tui_lipan::TestBackend;
use tui_lipan::prelude::*;
use tui_lipan::{TablePageRequest, TablePages};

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
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        BYTES.fetch_add(size, Ordering::Relaxed);
        unsafe { System.realloc(ptr, layout, size) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

struct Logs {
    filter: &'static str,
}
impl Component for Logs {
    type Properties = usize;
    type State = LogBuffer;
    type Message = usize;
    fn create_state(&self, size: &usize) -> LogBuffer {
        let mut buffer = LogBuffer::new(*size);
        buffer.extend((0..*size).map(|i| LogEntry::info(format!("request {i} done"))));
        buffer
    }
    fn update(&mut self, i: usize, ctx: &mut Context<Self>) -> Update {
        ctx.state.push(LogEntry::info(format!("tail {i} done")));
        Update::render()
    }
    fn view(&self, ctx: &Context<Self>) -> Element {
        LogView::new()
            .buffer(&ctx.state)
            .substring()
            .filter(self.filter)
            .into()
    }
}

const BRANCHES: usize = 20;

/// Replaces one leaf of a small open branch beside larger ones and moves the ID selection.
struct Branches;
impl Component for Branches {
    type Properties = usize;
    type State = (Vec<TreeNode>, usize);
    type Message = usize;
    fn create_state(&self, size: &usize) -> Self::State {
        let leaves = |b| if b == 0 { 100 } else { size / BRANCHES };
        let branches = (0..BRANCHES).map(|b| branch(b, leaves(b), 0));
        (branches.collect(), 0)
    }
    fn update(&mut self, i: usize, ctx: &mut Context<Self>) -> Update {
        ctx.state.0[0] = branch(0, 100, i);
        ctx.state.1 = i;
        Update::render()
    }
    fn view(&self, ctx: &Context<Self>) -> Element {
        Tree::forest(ctx.state.0.iter().cloned())
            .selected_id(ItemId::from(ctx.state.1))
            .into()
    }
}

fn branch(b: usize, leaves: usize, edit: usize) -> TreeNode {
    TreeNode::new(format!("branch {b}"))
        .expanded(true)
        .children((0..leaves).map(|i| {
            let edit = if i == 0 { edit } else { 0 };
            TreeNode::new(format!("leaf {i} {edit}")).id(b * 10_000 + i)
        }))
}

/// Scrolls through rows that load on demand and answers each request at once.
struct Pages;
impl Component for Pages {
    type Properties = usize;
    type State = (TablePages, usize);
    type Message = (usize, Option<TablePageRequest>);
    fn create_state(&self, _: &usize) -> Self::State {
        (TablePages::new(), 0)
    }
    fn update(&mut self, (i, request): Self::Message, ctx: &mut Context<Self>) -> Update {
        let Some(request) = request else {
            ctx.state.1 = i * 100;
            return Update::render();
        };
        let rows = request.rows();
        ctx.state.0.insert(
            &request,
            ctx.props,
            rows.map(|i| TableRow::new([i.to_string()]).id(i)),
        );
        Update::render()
    }
    fn view(&self, ctx: &Context<Self>) -> Element {
        Table::new()
            .columns([TableColumn::new("id", "ID")])
            .pages(&ctx.state.0)
            .on_load(ctx.link().callback(|request| (0, Some(request))))
            .selected(ctx.state.1)
            .scrollbar(true)
            .into()
    }
}

struct Rows;
impl Component for Rows {
    type Properties = usize;
    type State = (Arc<[TableRow]>, usize);
    type Message = usize;
    fn create_state(&self, size: &usize) -> Self::State {
        let rows = (0..*size).map(|i| TableRow::new([i.to_string(), "ready".into()]).id(i));
        (rows.collect(), 0)
    }
    fn update(&mut self, i: usize, ctx: &mut Context<Self>) -> Update {
        ctx.state.1 = i;
        Update::render()
    }
    fn view(&self, ctx: &Context<Self>) -> Element {
        Table::new()
            .columns([
                TableColumn::new("id", "ID"),
                TableColumn::new("state", "State"),
            ])
            .rows_arc(ctx.state.0.clone())
            .selected_id(ItemId::from(ctx.state.1))
            .scrollbar(true)
            .into()
    }
}

/// Median bytes allocated and microseconds spent per update.
fn sample<C>(component: C, size: usize, message: fn(usize) -> C::Message) -> (usize, u128)
where
    C: Component<Properties = usize>,
{
    let mut b = TestBackend::new_with_props(component, size);
    b.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 80,
        h: 24,
    });
    b.render();
    let settle = |b: &mut TestBackend<C>| {
        for _ in 0..4 {
            b.pump().unwrap();
            b.render();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    };
    settle(&mut b);
    b.dispatch(message(1)).unwrap();
    settle(&mut b);
    let mut samples: Vec<_> = (2..11)
        .map(|i| {
            let bytes = BYTES.load(Ordering::Relaxed);
            let start = Instant::now();
            b.dispatch(message(i)).unwrap();
            b.render();
            let us = start.elapsed().as_micros();
            settle(&mut b);
            (BYTES.load(Ordering::Relaxed) - bytes, us)
        })
        .collect();
    samples.sort_unstable();
    samples[4]
}

/// Median bytes and microseconds at a collection size.
type Case<'a> = &'a dyn Fn(usize) -> (usize, u128);

/// Sixteen times the rows may not double the allocations of an update.
#[test]
fn work_does_not_follow_collection_size() {
    let logs = |filter| move |size| sample(Logs { filter }, size, |i| i);
    let cases: [(&str, Case<'_>); 5] = [
        ("log append", &logs("")),
        ("filtered log append", &logs("done")),
        ("tree edit", &|size| sample(Branches, size, |i| i)),
        ("table select", &|size| sample(Rows, size, |i| i)),
        ("table page", &|size| sample(Pages, size, |i| (i, None))),
    ];
    let mut failed = Vec::new();
    for (name, run) in cases {
        let (small, large) = (run(2_000), run(32_000));
        println!("{name:<20} 2,000 rows {small:?}   32,000 rows {large:?}");
        if large.0 > small.0 * 2 {
            failed.push(name);
        }
    }
    assert!(
        failed.is_empty(),
        "work grew with the collection: {failed:?}"
    );
}
