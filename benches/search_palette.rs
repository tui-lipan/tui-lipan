//! End-to-end fuzzy ranking, including query preparation and sorting.
use std::hint::black_box;

use criterion::{BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use tui_lipan::{ItemDescription, SearchItem, rank_search_palette_indices};

fn bench_search_palette(c: &mut Criterion) {
    let paths = [
        "src/widgets/search_palette/matching.rs",
        "src/widgets/list/render.rs",
        "src/app/runner/event_loop.rs",
        "src/render/renderers/input.rs",
        "src/utils/text.rs",
        "examples/file_tree.rs",
        "docs/widgets/overlays.md",
        "tests/suites/contracts/rsx_constructors.rs",
    ];
    let commands = [
        ("Checkout branch", "switch", "Git", "Ctrl+B"),
        ("Open file", "find", "Workspace", "Ctrl+P"),
        ("Git status", "changes", "Repository", "Ctrl+S"),
        ("Toggle sidebar", "panel", "View", "Ctrl+E"),
        ("Show history", "git log", "Repository", "Ctrl+H"),
        ("Format document", "pretty", "Editor", "Ctrl+D"),
        ("Open settings", "preferences", "Workspace", "Ctrl+,"),
        ("Run task", "build", "Project", "Ctrl+T"),
    ];
    let cities = [
        "Café à Paris",
        "Łódź",
        "東京",
        "Αθήνα",
        "Zürich",
        "Bogotá",
        "臺北",
        "서울",
    ];

    let mut files = Vec::new();
    let mut actions = Vec::new();
    let mut places = Vec::new();
    for i in 0..8192 {
        let path = paths[i % paths.len()];
        files.push(SearchItem::new(format!("project-{i:04}/{path}"), i));

        let (label, alias, group, key) = commands[i % commands.len()];
        actions.push(
            SearchItem::new(format!("{label} {i}"), i)
                .alias(alias)
                .description(ItemDescription::new().left(group).right(key)),
        );

        let city = cities[i % cities.len()];
        places.push(SearchItem::new(format!("{city} {i}"), i));
    }

    let mut group = c.benchmark_group("search_palette");
    for (name, items, query) in [
        ("small", &actions[..64], "git"),
        ("miss", &files[..], "xyz"),
        ("sparse", &files, "094spl"),
        ("fuzzy", &files, "spl"),
        ("dense", &files, "rs"),
        ("multi_term", &files, "src render"),
        ("multi_field", &actions, "git"),
        ("unicode", &places, "cafe"),
    ] {
        let matches = rank_search_palette_indices(items, query).len();
        let id = BenchmarkId::new(name, format!("{matches}_of_{}", items.len()));
        group.throughput(Throughput::Elements(items.len() as u64));
        group.bench_function(id, |b| {
            b.iter(|| rank_search_palette_indices(black_box(items), black_box(query)));
        });
    }
    group.finish();
}

criterion_group!(benches, bench_search_palette);
criterion_main!(benches);
