use std::hint::black_box;
use std::sync::Arc;
use std::time::Duration;

use criterion::{Criterion, SamplingMode, criterion_group, criterion_main};
use tui_lipan::prelude::*;
use tui_lipan::{
    IMAGE_SENTINEL_BASE, ImageContent, ImageFormat, SENTINEL_BASE, TestBackend, TextAreaImageMode,
    TextAreaSentinel,
};

#[derive(Clone)]
struct BenchDataset {
    value: Arc<str>,
    cursor_positions: Vec<usize>,
    sentinels: Vec<TextAreaSentinel>,
    images: Vec<ImageContent>,
}

fn dummy_image(seed: u8) -> ImageContent {
    let bytes = [seed; 32];
    ImageContent::from_bytes(&bytes, ImageFormat::Png)
}

fn build_dataset(blocks: usize) -> BenchDataset {
    let custom0 = char::from_u32(SENTINEL_BASE as u32).unwrap_or(SENTINEL_BASE);
    let custom1 = char::from_u32(SENTINEL_BASE as u32 + 1).unwrap_or(SENTINEL_BASE);
    let image0 = char::from_u32(IMAGE_SENTINEL_BASE as u32).unwrap_or(IMAGE_SENTINEL_BASE);
    let image1 = char::from_u32(IMAGE_SENTINEL_BASE as u32 + 1).unwrap_or(IMAGE_SENTINEL_BASE);

    let mut section = String::new();
    section.push_str(
        "ASCII prose: The quick brown fox jumps over lazy logs beside a warm terminal glow.\n",
    );
    section.push_str("Long URL: https://bench.example.com/superlongpathwithoutbreaks/superlongpathwithoutbreaks/superlongpathwithoutbreaks?query=abcdefghijklmnopqrstuvwxyz0123456789\n");
    section.push_str("Mixed CJK: Rust and UI \u{6DF7}\u{5408}\u{6587}\u{672C} with \u{65E5}\u{672C}\u{8A9E} and \u{D55C}\u{AE00} in one row.\n");
    section.push_str("Arabic sample: \u{0645}\u{0631}\u{062D}\u{0628}\u{0627} \u{0628}\u{0643}\u{0645} \u{0641}\u{064A} \u{0627}\u{062E}\u{062A}\u{0628}\u{0627}\u{0631} \u{0625}\u{0639}\u{0627}\u{062F}\u{0629} \u{0627}\u{0644}\u{062A}\u{062F}\u{0641}\u{0642}.\n");
    section.push_str(
        "Emoji-heavy: \u{1F600}\u{1F680}\u{2728}\u{1F9EA}\u{1F525}\u{1F4C8}\u{1F916}\u{1F9E0}\u{1F9F5}\u{1F6F0}\u{FE0F} repeated for cursor movement stability.\n",
    );
    section.push_str("Hard breaks + tabs:\tcol_a\tcol_b\nline_two\nline_three\tindented\n");
    section.push_str(&format!(
        "Sentinels: custom({custom0}) then custom({custom1}) and images({image0}{image1}) inline.\n"
    ));

    let mut text = String::with_capacity(section.len() * blocks.saturating_mul(2));
    for i in 0..blocks {
        text.push_str(&section);
        text.push_str(&format!("Block {i}: reconcile and wrap stress marker.\n\n"));
    }

    let value: Arc<str> = Arc::from(text);
    let mut boundaries: Vec<usize> = value.char_indices().map(|(idx, _)| idx).collect();
    boundaries.push(value.len());

    let stride = (boundaries.len() / 24).max(1);
    let mut cursor_positions: Vec<usize> = boundaries
        .iter()
        .step_by(stride)
        .copied()
        .chain(std::iter::once(value.len()))
        .collect();
    cursor_positions.sort_unstable();
    cursor_positions.dedup();

    BenchDataset {
        value,
        cursor_positions,
        sentinels: vec![
            TextAreaSentinel::new("tag:alpha"),
            TextAreaSentinel::new("tag:beta"),
        ],
        images: vec![dummy_image(17), dummy_image(193)],
    }
}

fn with_tail(base: &BenchDataset) -> Arc<str> {
    Arc::from(format!(
        "{}\nTail: value toggle forces cache miss and reconcile.\n",
        base.value
    ))
}

struct BenchTextArea;

#[derive(Clone)]
enum BenchMsg {
    Value(Arc<str>),
    Cursor(usize),
    Wrap(bool),
}

struct BenchState {
    #[cfg(feature = "syntax-syntect")]
    language: Option<&'static str>,
    value: Arc<str>,
    cursor: usize,
    wrap: bool,
    sentinels: Vec<TextAreaSentinel>,
    images: Vec<ImageContent>,
}

impl Default for BenchState {
    fn default() -> Self {
        let data = build_dataset(4);
        Self {
            #[cfg(feature = "syntax-syntect")]
            language: None,
            value: data.value,
            cursor: 0,
            wrap: true,
            sentinels: data.sentinels,
            images: data.images,
        }
    }
}

impl Component for BenchTextArea {
    type Message = BenchMsg;
    type Properties = ();
    type State = BenchState;

    fn create_state(&self, _props: &Self::Properties) -> Self::State {
        BenchState::default()
    }

    fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
        match msg {
            BenchMsg::Value(value) => {
                ctx.state.value = value;
                ctx.state.cursor = ctx.state.cursor.min(ctx.state.value.len());
            }
            BenchMsg::Cursor(cursor) => {
                ctx.state.cursor = cursor.min(ctx.state.value.len());
            }
            BenchMsg::Wrap(wrap) => {
                ctx.state.wrap = wrap;
            }
        }
        Update::full()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        #[cfg(feature = "syntax-syntect")]
        if let Some(language) = ctx.state.language {
            return TextArea::new(ctx.state.value.clone())
                .line_numbers(true)
                .wrap(false)
                .language(language)
                .color_strategy(SyntectStrategy::default())
                .into();
        }
        TextArea::new(ctx.state.value.clone())
            .cursor(ctx.state.cursor)
            .wrap(ctx.state.wrap)
            .line_numbers(true)
            .scrollbar(true)
            .h_scrollbar(true)
            .image_mode(TextAreaImageMode::Inline)
            .image_placeholder("[Img X]")
            .sentinels(ctx.state.sentinels.clone())
            .images(ctx.state.images.clone())
            .into()
    }
}

fn bench_text_area_reconcile(c: &mut Criterion) {
    let base = build_dataset(10);
    let miss_value = with_tail(&base);
    let large = build_dataset(80);

    let mut warm_backend = TestBackend::new(BenchTextArea);
    warm_backend.state_mut().value = base.value.clone();
    warm_backend.state_mut().sentinels = base.sentinels.clone();
    warm_backend.state_mut().images = base.images.clone();
    warm_backend.state_mut().cursor = 0;
    warm_backend.render();

    let mut toggle_backend = TestBackend::new(BenchTextArea);
    toggle_backend.state_mut().value = base.value.clone();
    toggle_backend.state_mut().sentinels = base.sentinels.clone();
    toggle_backend.state_mut().images = base.images.clone();
    toggle_backend.state_mut().cursor = base.value.len() / 3;
    toggle_backend.render();

    let mut reflow_backend = TestBackend::new(BenchTextArea);
    reflow_backend.state_mut().value = base.value.clone();
    reflow_backend.state_mut().sentinels = base.sentinels.clone();
    reflow_backend.state_mut().images = base.images.clone();
    reflow_backend.state_mut().cursor = base.value.len() / 4;
    reflow_backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 132,
        h: 36,
    });
    reflow_backend.render();

    let mut cursor_backend = TestBackend::new(BenchTextArea);
    cursor_backend.state_mut().value = base.value.clone();
    cursor_backend.state_mut().sentinels = base.sentinels.clone();
    cursor_backend.state_mut().images = base.images.clone();
    cursor_backend.state_mut().cursor = 0;
    cursor_backend.render();
    let cursor_positions = base.cursor_positions.clone();

    let mut wrap_backend = TestBackend::new(BenchTextArea);
    wrap_backend.state_mut().value = large.value.clone();
    wrap_backend.state_mut().sentinels = large.sentinels.clone();
    wrap_backend.state_mut().images = large.images.clone();
    wrap_backend.state_mut().cursor = large.value.len() / 2;
    wrap_backend.state_mut().wrap = false;
    wrap_backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 84,
        h: 40,
    });
    wrap_backend.render();

    let mut group = c.benchmark_group("text_area_reconcile");
    group.warm_up_time(Duration::from_secs(2));
    group.measurement_time(Duration::from_secs(10));
    group.sample_size(70);
    group.sampling_mode(SamplingMode::Flat);

    group.bench_function("warm_cache_render", |b| {
        b.iter(|| {
            warm_backend.render();
            black_box(warm_backend.element());
        });
    });

    // A new revision on every dispatch prevents whole-value cache hits.
    // The cold backend starts with an empty editor mounted at the same size.
    let paragraph =
        "one two three four five six seven eight nine ten ".repeat(2) + "列 e\u{301} 👩‍💻\n";
    let half = paragraph.repeat(2048);
    let mount = |value: &str| {
        let mut backend = TestBackend::new_with_viewport(
            BenchTextArea,
            Rect {
                x: 0,
                y: 0,
                w: 80,
                h: 24,
            },
        );
        let state = backend.state_mut();
        state.value = Arc::from(value);
        state.sentinels.clear();
        state.images.clear();
        backend.render();
        backend
    };
    for cold in [false, true] {
        let mut editor = mount(&format!("{half}edit 0\n{half}"));
        let mut revision = 0;
        let case = if cold { "cold" } else { "local" };
        group.bench_function(format!("wrapped_edit/{case}"), |b| {
            b.iter_batched(
                || {
                    revision += 1;
                    let value = Arc::from(format!("{half}edit {revision}\n{half}"));
                    (cold.then(|| mount("")), value)
                },
                |(mut fresh, value)| {
                    let backend = fresh.as_mut().unwrap_or(&mut editor);
                    backend.dispatch(BenchMsg::Value(value)).unwrap();
                    black_box(backend.element());
                    fresh
                },
                criterion::BatchSize::PerIteration,
            );
        });
    }

    let mut flip_value = false;
    group.bench_function("cache_miss_value_toggle", |b| {
        b.iter(|| {
            flip_value = !flip_value;
            let value = if flip_value {
                base.value.clone()
            } else {
                miss_value.clone()
            };
            toggle_backend
                .dispatch(BenchMsg::Value(value))
                .expect("bench dispatch should succeed");
            black_box(toggle_backend.element());
        });
    });

    let mut wide = false;
    group.bench_function("reflow_on_width_change", |b| {
        b.iter(|| {
            wide = !wide;
            let width = if wide { 140 } else { 78 };
            reflow_backend.set_viewport(Rect {
                x: 0,
                y: 0,
                w: width,
                h: 36,
            });
            reflow_backend.render();
            black_box(reflow_backend.element());
        });
    });

    let mut cursor_idx = 0usize;
    group.bench_function("cursor_move_same_text", |b| {
        b.iter(|| {
            cursor_idx = (cursor_idx + 1) % cursor_positions.len();
            cursor_backend
                .dispatch(BenchMsg::Cursor(cursor_positions[cursor_idx]))
                .expect("bench dispatch should succeed");
            black_box(cursor_backend.element());
        });
    });

    // A hard line end may need an extra cell for the caret. Exercise both
    // short and full rows on a document whose wrapping is already cached.
    let mut ends = TestBackend::new(BenchTextArea);
    let source = include_str!("../docs/widgets/input.md");
    ends.state_mut().value = Arc::from(source);
    ends.state_mut().sentinels.clear();
    ends.state_mut().images.clear();
    ends.state_mut().wrap = true;
    ends.render();
    let mut offsets = source.match_indices('\n').step_by(5).cycle();
    group.bench_function("cursor_at_line_ends", |b| {
        b.iter(|| {
            let (cursor, _) = offsets.next().expect("fixture has line endings");
            ends.dispatch(BenchMsg::Cursor(cursor)).unwrap();
            black_box(ends.element());
        });
    });

    let mut wrap_enabled = false;
    group.bench_function("wrap_on_large_multiline_value", |b| {
        b.iter(|| {
            wrap_enabled = !wrap_enabled;
            wrap_backend
                .dispatch(BenchMsg::Wrap(wrap_enabled))
                .expect("bench dispatch should succeed");
            black_box(wrap_backend.element());
        });
    });

    #[cfg(feature = "syntax-syntect")]
    for (lang, source) in [
        ("rs", include_str!("../src/widgets/text_area/layout.rs")),
        ("md", include_str!("../docs/text-editing.md")),
    ] {
        let mut backend = TestBackend::new(BenchTextArea);
        backend.state_mut().language = Some(lang);
        backend.state_mut().value = Arc::from(source);
        backend.render();
        let middle = source
            .match_indices('\n')
            .nth(source.lines().count() / 2)
            .unwrap()
            .0;
        let mut edit = 0;
        group.bench_function(format!("syntax_edit/{lang}"), |b| {
            b.iter_batched(
                || {
                    // Distinct revisions prevent exact whole-value cache hits.
                    edit += 1;
                    let mut value = source.to_owned();
                    value.insert_str(middle, &format!(" // edit {edit}"));
                    BenchMsg::Value(value.into())
                },
                |msg| {
                    backend
                        .dispatch(msg)
                        .expect("bench dispatch should succeed");
                    black_box(backend.element());
                },
                criterion::BatchSize::LargeInput,
            );
        });
    }

    // Tab switching: alternate between two documents in one editor.
    #[cfg(feature = "syntax-syntect")]
    for (lang, first, second) in [
        (
            "rs",
            include_str!("../src/widgets/text_area/layout.rs"),
            include_str!("../src/widgets/text_area/reconcile.rs"),
        ),
        (
            "md",
            include_str!("../docs/text-editing.md"),
            include_str!("../docs/perf.md"),
        ),
    ] {
        let mut backend = TestBackend::new(BenchTextArea);
        backend.state_mut().language = Some(lang);
        let docs = [Arc::<str>::from(first), Arc::<str>::from(second)];
        for doc in &docs {
            backend.state_mut().value = doc.clone();
            backend.render();
        }
        let mut current = 0;
        group.bench_function(format!("syntax_switch/{lang}"), |b| {
            b.iter(|| {
                current ^= 1;
                backend
                    .dispatch(BenchMsg::Value(docs[current].clone()))
                    .expect("bench dispatch should succeed");
                black_box(backend.element());
            });
        });
    }

    group.finish();
}

criterion_group!(text_area_benches, bench_text_area_reconcile);
criterion_main!(text_area_benches);
