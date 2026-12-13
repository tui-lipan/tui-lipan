#![cfg(feature = "diff-view")]

use std::fmt::Write;
use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use tui_lipan::prelude::*;
use tui_lipan::{DiffData, DiffDataConfig, TestBackend};

struct Review(DiffData);

impl Component for Review {
    type State = ();
    type Properties = ();
    type Message = ();

    fn create_state(&self, _: &()) {}

    fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _: &Context<Self>) -> Element {
        DiffView::new()
            .with_diff(self.0.clone())
            .mode(DiffViewMode::Unified)
            .into()
    }
}

fn diff_view(c: &mut Criterion) {
    let mut group = c.benchmark_group("diff_view");
    for (name, count, every, repeated) in [
        ("single", 4000, 8000, false),
        ("sparse", 4000, 200, false),
        ("replacement", 1000, 1, false),
        ("repeated", 4000, 50, true),
        ("repeated_dense", 4000, 10, true),
    ] {
        let mut left = String::new();
        let mut right = String::new();
        for i in 0..count {
            let line = format!("value {}\n", if repeated { i % 4 } else { i });
            left.push_str(&line);
            if i % every == 0 {
                writeln!(right, "new {i}").unwrap();
            } else {
                right.push_str(&line);
            }
        }
        group.bench_function(name, |b| {
            b.iter(|| {
                DiffData::with_config(
                    black_box(&left),
                    black_box(&right),
                    DiffDataConfig {
                        word_diff: false,
                        ..Default::default()
                    },
                )
            })
        });
    }

    let mut patch = String::from("@@ -1,512 +1,512 @@\n");
    for (sign, word) in [('-', "before"), ('+', "after")] {
        for i in 0..512 {
            writeln!(
                patch,
                "{sign}let item_{i} = łąka {word} changes in a long line of words 壹;"
            )
            .unwrap();
        }
    }
    for (name, word_diff) in [("patch_plain", false), ("patch_words", true)] {
        group.bench_function(name, |b| {
            b.iter(|| {
                DiffData::from_patch_with_config(
                    black_box(&patch),
                    DiffDataConfig {
                        word_diff,
                        ..Default::default()
                    },
                )
            })
        });
    }

    // Include lazy word comparison. Vary one row to avoid reusing pane caches.
    let patch = patch.replace("+1,512", "+1,513");
    let mut index = 0;
    group.bench_function("patch_first_render", |b| {
        b.iter(|| {
            index += 1;
            let data = DiffData::from_patch(&format!("{patch}+new {index}\n"));
            let mut backend = TestBackend::new(Review(data));
            backend.render();
            black_box(backend);
        })
    });
    group.finish();
}

criterion_group!(benches, diff_view);
criterion_main!(benches);
