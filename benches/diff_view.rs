#![cfg(feature = "diff-view")]

use std::fmt::Write;
use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use tui_lipan::prelude::*;
use tui_lipan::{DiffData, DiffDataConfig, DiffDocument, TestBackend};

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

    // One transaction replaces the first byte on 50 nearby lines. Measure
    // through snapshot construction, excluding layout and painting.
    let base: String = (0..4000).map(|i| format!("item {i:04}\n")).collect();
    let changes = |value: &'static str| {
        (1950..2000)
            .rev()
            .map(|i| (i * 10..i * 10 + 1, value))
            .collect::<Vec<_>>()
    };
    let batches = [changes("I"), changes("X")];
    let config = DiffDataConfig {
        context_lines: Some(3),
        ..Default::default()
    };
    group.bench_function("edit_full", |b| {
        let mut text = base.clone();
        let mut turn = 0;
        b.iter(|| {
            turn ^= 1;
            for (range, value) in &batches[turn] {
                text.replace_range(range.clone(), value);
            }
            DiffData::with_config(&base, &text, config.clone())
        })
    });
    for (name, batch) in [("edit_separate", false), ("edit_batch", true)] {
        group.bench_function(name, |b| {
            let mut doc = DiffDocument::new(base.as_str(), base.as_str());
            let mut turn = 0;
            b.iter(|| {
                turn ^= 1;
                if batch {
                    doc.replace_ranges(&batches[turn]).unwrap();
                } else {
                    for (range, value) in &batches[turn] {
                        doc.replace_range(range.clone(), value).unwrap();
                    }
                }
                DiffData::from_document_with_config(&doc, config.clone())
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
