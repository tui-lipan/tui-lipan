//! A selection step across large lists. Text and composed rows show the same data.
//! Numbered rows exercise shared column widths, wrapping and automatic height.
use std::hint::black_box;
use std::time::Duration;

use criterion::{Criterion, SamplingMode, criterion_group, criterion_main};
use tui_lipan::TestBackend;
use tui_lipan::prelude::*;

enum Rows {
    Text,
    Composed,
    Numbered,
}

impl Rows {
    fn count(&self) -> usize {
        match self {
            Self::Text | Self::Composed => 1000,
            Self::Numbered => 500,
        }
    }
}

impl Component for Rows {
    type Message = ();
    type Properties = ();
    type State = usize;

    fn create_state(&self, _props: &Self::Properties) -> Self::State {
        0
    }

    fn update(&mut self, _msg: (), ctx: &mut Context<Self>) -> Update {
        ctx.state = (ctx.state + 1) % self.count();
        Update::full()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let mut list = List::new();
        if matches!(self, Self::Numbered) {
            list = list.height(Length::Auto);
        }
        list.items((0..self.count()).map(|index| {
            let label = format!("row-{index:04}");
            let item = ListItem::new(label.clone()).description("12m");
            match self {
                Self::Text => item,
                Self::Numbered => item.numbered(index).primary_wrap_description(true),
                Self::Composed => item.key(label.clone()).content(
                    HStack::new()
                        .child(Text::new(label).width(Length::Flex(1)))
                        .child(Text::new("12m")),
                ),
            }
        }))
        .selected(ctx.state)
        .force_scroll_to_selected(true)
        .into()
    }
}

fn backend(rows: Rows) -> TestBackend<Rows> {
    let mut backend = TestBackend::new(rows);
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 80,
        h: 24,
    });
    backend.render();
    backend
}

fn bench_list_rows(c: &mut Criterion) {
    let mut group = c.benchmark_group("list_rows");
    group.warm_up_time(Duration::from_secs(2));
    group.measurement_time(Duration::from_secs(10));
    group.sample_size(40);
    group.sampling_mode(SamplingMode::Flat);

    for (name, rows) in [
        ("text_select_1000", Rows::Text),
        ("composed_select_1000", Rows::Composed),
        ("numbered_wrap_select_500", Rows::Numbered),
    ] {
        let mut backend = backend(rows);
        group.bench_function(name, |b| {
            b.iter(|| {
                backend.dispatch(()).expect("dispatch should succeed");
                black_box(backend.capture_frame());
            });
        });
    }

    group.finish();
}

criterion_group!(list_rows_benches, bench_list_rows);
criterion_main!(list_rows_benches);
