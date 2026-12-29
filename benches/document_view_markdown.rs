#![cfg(feature = "markdown")]

use std::hint::black_box;
use std::sync::Arc;
use std::time::Duration;

use criterion::{
    BenchmarkId, Criterion, SamplingMode, Throughput, criterion_group, criterion_main,
};
use tui_lipan::TestBackend;
use tui_lipan::prelude::*;
use tui_lipan::{ContentFormatter, DocumentTableWidthMode, FormatInput, FormattedDocument};

fn build_markdown(base_rows: usize) -> String {
    let mut out = String::new();
    out.push_str("# Render Benchmark\n\n");
    out.push_str("| Service | Region | Build | Duration | Status | Owner |\n");
    out.push_str("|:--------|:-------|------:|---------:|:-------|:------|\n");
    for i in 0..base_rows {
        let status = if i % 7 == 0 { "warn" } else { "ok" };
        let region = match i % 5 {
            0 => "eu-central-1",
            1 => "us-east-1",
            2 => "eu-west-1",
            3 => "ap-southeast-1",
            _ => "us-west-2",
        };
        out.push_str(&format!(
            "| svc-{i} | {region} | {} | 00:{:02}:{:02} | {status} | team-{} |\n",
            1000 + i,
            (i * 3) % 60,
            (i * 7) % 60,
            i % 9
        ));
    }
    out.push_str("\n## Notes\n\n");
    for i in 0..(base_rows / 4).max(4) {
        out.push_str(&format!(
            "- Entry {i}: long markdown paragraph for wrapping, layout and style application.\n"
        ));
    }
    out
}

struct BenchDoc;

#[derive(Default)]
struct BenchState {
    value: Arc<str>,
}

#[derive(Clone)]
enum BenchMsg {
    Set(Arc<str>),
}

impl Component for BenchDoc {
    type Message = BenchMsg;
    type Properties = ();
    type State = BenchState;

    fn create_state(&self, _props: &Self::Properties) -> Self::State {
        BenchState {
            value: Arc::from(build_markdown(64)),
        }
    }

    fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
        match msg {
            BenchMsg::Set(value) => {
                ctx.state.value = value;
                Update::full()
            }
        }
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        DocumentView::new(ctx.state.value.clone())
            .markdown()
            .wrap(false)
            .table_wrap(true)
            .table_width_mode(DocumentTableWidthMode::Fill)
            .table_outer_frame(true)
            .table_column_separators(true)
            .table_cell_padding(1)
            .line_numbers(true)
            .scrollbar(true)
            .h_scrollbar(true)
            .into()
    }
}

fn bench_markdown_formatter(c: &mut Criterion) {
    let formatter = MarkdownFormatter::default();
    let docs = [
        ("small", build_markdown(32)),
        ("medium", build_markdown(256)),
        ("large", build_markdown(1024)),
    ];

    let mut group = c.benchmark_group("document_view_markdown_formatter");
    group.warm_up_time(Duration::from_secs(2));
    group.measurement_time(Duration::from_secs(8));
    group.sample_size(80);
    for (name, doc) in &docs {
        group.throughput(Throughput::Bytes(doc.len() as u64));
        group.bench_with_input(BenchmarkId::from_parameter(name), doc, |b, input| {
            b.iter(|| {
                black_box(formatter.format(FormatInput {
                    value: black_box(input.as_str()),
                    content_type: Some("markdown"),
                    document_styles: None,
                }))
            });
        });
    }
    group.finish();
}

fn bench_document_view_reconcile(c: &mut Criterion) {
    let doc_a: Arc<str> = Arc::from(build_markdown(256));
    let doc_b: Arc<str> = Arc::from(format!("{}\n\nextra tail", doc_a));

    let mut backend = TestBackend::new(BenchDoc);
    backend.state_mut().value = doc_a.clone();
    backend.render();

    let mut group = c.benchmark_group("document_view_markdown_reconcile");
    group.warm_up_time(Duration::from_secs(2));
    group.measurement_time(Duration::from_secs(10));
    group.sample_size(70);
    group.sampling_mode(SamplingMode::Flat);

    group.bench_function("warm_cache_render", |b| {
        b.iter(|| {
            backend.render();
            black_box(backend.element());
        });
    });

    let mut flip = false;
    group.bench_function("cache_miss_value_toggle", |b| {
        b.iter(|| {
            flip = !flip;
            let value = if flip { doc_a.clone() } else { doc_b.clone() };
            backend
                .dispatch(BenchMsg::Set(value))
                .expect("bench dispatch should succeed");
            black_box(backend.element());
        });
    });

    let mut wide = false;
    group.bench_function("reflow_on_width_change", |b| {
        b.iter(|| {
            wide = !wide;
            let width = if wide { 140 } else { 88 };
            backend.set_viewport(Rect {
                x: 0,
                y: 0,
                w: width,
                h: 36,
            });
            backend.render();
            black_box(backend.element());
        });
    });

    #[cfg(feature = "syntax-syntect")]
    for kib in [16, 64] {
        let row = "fn hello(n: u32) -> u32 { n + 42 }\n";
        let body = row.repeat(kib * 1024 / row.len());
        let mut revision = 0;
        group.bench_function(BenchmarkId::new("append_rust_fence_kib", kib), |b| {
            // Start a distinct stream every 32 chunks. Exclude the initial
            // parse and avoid hits on previously measured document values.
            b.iter_custom(|iterations| {
                let mut elapsed = Duration::ZERO;
                let mut value = String::new();
                for i in 0..iterations {
                    if i % 32 == 0 {
                        revision += 1;
                        value = format!("```rust\n// revision {revision}\n{body}");
                        backend
                            .dispatch(BenchMsg::Set(Arc::from(value.as_str())))
                            .unwrap();
                    }
                    value.push_str("let next = 42;\n");
                    let next = BenchMsg::Set(Arc::from(value.as_str()));
                    let start = std::time::Instant::now();
                    backend.dispatch(next).unwrap();
                    black_box(backend.element());
                    elapsed += start.elapsed();
                }
                elapsed
            });
        });
    }

    group.finish();
}

#[derive(Clone)]
struct ColdMarkdownFormatter(MarkdownFormatter);

impl ContentFormatter for ColdMarkdownFormatter {
    fn format(&self, input: FormatInput<'_>) -> FormattedDocument {
        self.0.format(input)
    }

    fn cache_key(&self) -> u64 {
        self.0.cache_key()
    }

    fn measure_cache_key(&self) -> u64 {
        self.0.measure_cache_key()
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }

    fn clone_box(&self) -> Box<dyn ContentFormatter> {
        Box::new(self.clone())
    }
}

struct StreamBenchDoc {
    cold_only: bool,
}

impl Component for StreamBenchDoc {
    type Message = BenchMsg;
    type Properties = ();
    type State = BenchState;

    fn create_state(&self, _: &Self::Properties) -> Self::State {
        BenchState::default()
    }

    fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
        match msg {
            BenchMsg::Set(value) => {
                ctx.state.value = value;
                Update::full()
            }
        }
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let base = DocumentView::new(ctx.state.value.clone())
            .markdown()
            .wrap(false)
            .border(false)
            .scrollbar(false);
        if self.cold_only {
            base.formatter(ColdMarkdownFormatter(MarkdownFormatter::default()))
                .into()
        } else {
            base.into()
        }
    }
}

fn bench_markdown_streaming(c: &mut Criterion) {
    let cases: [(&str, String, &str); 3] = [
        (
            "long_paragraph_32k",
            "The quick brown fox jumps over the lazy dog with **bold**, `code`, and [link](https://example.org) and café 🌿. "
                .repeat(280),
            "plus **more** and `tail` tokens ",
        ),
        (
            "tight_list_32k",
            (0..500)
                .map(|i| format!("- Entry {i}: **status** `ok` see [doc](https://example.org/{i})\n"))
                .collect(),
            "- Entry next: **status** `ok` see [doc](https://example.org/next)\n",
        ),
        (
            "unfinished_fence_64k",
            format!(
                "```rust\n{}",
                "fn hello(n: u32) -> u32 { n.wrapping_add(42) }\n".repeat(1400)
            ),
            "let next = hello(42);\n",
        ),
    ];

    let mut group = c.benchmark_group("document_view_markdown_streaming");
    group.warm_up_time(Duration::from_secs(1));
    group.measurement_time(Duration::from_secs(4));
    group.sample_size(40);
    group.sampling_mode(SamplingMode::Flat);

    for (name, seed, delta) in &cases {
        for (mode, cold_only) in [("stream", false), ("cold", true)] {
            let mut backend = TestBackend::new(StreamBenchDoc { cold_only });
            let mut revision = 0usize;
            group.bench_function(BenchmarkId::new(*name, mode), |b| {
                b.iter_custom(|iterations| {
                    let mut elapsed = Duration::ZERO;
                    let mut value = String::new();
                    for i in 0..iterations {
                        if i % 32 == 0 {
                            revision += 1;
                            value = if name.starts_with("unfinished_fence") {
                                format!(
                                    "```rust\n// rev {revision}\n{}",
                                    &seed["```rust\n".len()..]
                                )
                            } else if name.starts_with("tight_list") {
                                format!("- Revision {revision}\n{seed}")
                            } else {
                                format!("Revision {revision} {seed}")
                            };
                            backend
                                .dispatch(BenchMsg::Set(Arc::from(value.as_str())))
                                .unwrap();
                        }
                        value.push_str(delta);
                        let next = BenchMsg::Set(Arc::from(value.as_str()));
                        let start = std::time::Instant::now();
                        backend.dispatch(next).unwrap();
                        black_box(backend.element());
                        elapsed += start.elapsed();
                    }
                    elapsed
                });
            });
        }
    }

    group.finish();
}

criterion_group!(
    document_view_benches,
    bench_markdown_formatter,
    bench_document_view_reconcile,
    bench_markdown_streaming
);
criterion_main!(document_view_benches);
