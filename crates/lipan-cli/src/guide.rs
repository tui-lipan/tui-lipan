//! Offline search over the same widget guides published by the library.

use crate::playground::{Message, Playground};
use crate::widgets::registry::LoadedRegistries;
use tui_lipan::prelude::*;

/// `build.rs` sets the directory: the packaged copy, or `docs/widgets` in a checkout.
macro_rules! widget_guide {
    ($file:literal) => {
        (
            $file,
            include_str!(concat!(env!("LIPAN_WIDGET_GUIDES"), "/", $file)),
        )
    };
}

const CUSTOM: (&str, &str) = widget_guide!("custom.md");
const GUIDES: &[(&str, &str)] = &[
    widget_guide!("index.md"),
    widget_guide!("layout.md"),
    widget_guide!("data.md"),
    widget_guide!("display.md"),
    widget_guide!("input.md"),
    widget_guide!("feedback.md"),
    widget_guide!("tabs.md"),
    widget_guide!("overlays.md"),
    widget_guide!("diagrams.md"),
    widget_guide!("terminal.md"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum RegistryReturn {
    Demo,
    WidgetSearch,
    RegistrySearch,
    DocsSearch,
}

#[derive(Default)]
pub enum Page {
    #[default]
    Demo,
    WidgetSearch,
    ThemeSearch,
    Search,
    Article {
        body: &'static str,
        return_to_search: bool,
    },
    RegistrySearch,
    RegistryDetail {
        index: usize,
        return_to: RegistryReturn,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SearchTarget {
    BuiltIn(&'static str),
    Registry(usize),
}

/// Read a bundled page by its file name in `docs/widgets`.
pub fn page(file: &str) -> Option<&'static str> {
    GUIDES
        .iter()
        .chain([&CUSTOM])
        .find_map(|(name, text)| (*name == file).then_some(*text))
}

fn topics(
    guides: &'static [(&'static str, &'static str)],
) -> impl Iterator<Item = SearchItem<&'static str>> {
    guides
        .iter()
        .flat_map(|(_, guide)| guide.split("\n## ").skip(1))
        .chain(std::iter::once(CUSTOM.1.trim_start_matches("# ")))
        .filter_map(|section| {
            let (title, _) = section.split_once('\n')?;
            let label = title.split(" *(").next()?.split(" →").next()?;
            Some(SearchItem::new(label, section.trim()))
        })
}

pub fn article_for_widget(name: &str) -> Option<&'static str> {
    // A few guide headings qualify the name or cover several related widgets.
    let name = match name {
        "ClassDiagram" | "StateDiagram" | "ErDiagram" => {
            "ClassDiagram, StateDiagram, and ErDiagram"
        }
        "VStack" | "HStack" => "VStack / HStack",
        "Toast" => "Toast Notifications",
        "Terminal" => "Terminal (Low-Level)",
        _ => name,
    };
    // The index has category headings called Input and Tabs too.
    topics(&GUIDES[1..])
        .find(|item| item.label.eq_ignore_ascii_case(name))
        .map(|item| item.value)
}

pub fn search(ctx: &Context<Playground>, registries: &LoadedRegistries) -> Element {
    let builtin_items =
        topics(GUIDES).map(|item| SearchItem::new(item.label, SearchTarget::BuiltIn(item.value)));
    let registry_items = registries
        .widgets
        .iter()
        .enumerate()
        .map(|(index, widget)| {
            let badge = match &widget.registry_name {
                Some(name) => format!("[registry: {name}]"),
                None => "[registry]".to_owned(),
            };
            let mut item = SearchItem::new(widget.name.clone(), SearchTarget::Registry(index))
                .description(format!(
                    "{badge} {} — {}",
                    widget.category, widget.description
                ))
                .alias(widget.category.clone())
                .alias("registry");
            if let Some(crate_name) = &widget.crate_name {
                item = item.alias(crate_name.clone());
            }
            for tag in &widget.tags {
                item = item.alias(tag.clone());
            }
            for feature in &widget.features {
                item = item.alias(feature.clone());
            }
            item
        });
    Frame::new()
        .border(true)
        .title("Widget reference")
        .padding((0, 1))
        .footer_left("Enter open · Esc return")
        .child(
            SearchPalette::new()
                .input_key("topic")
                // All topics are short, bundled headings. Keep even a rapid
                // Enter on the current query as the guide grows past 100.
                .sync_match_limit(usize::MAX)
                .activate_on_click(true)
                .items(builtin_items.chain(registry_items))
                .placeholder("Search widgets and guides")
                .on_activate(ctx.link().callback(|event: SearchEvent<SearchTarget>| {
                    match event.item.value {
                        SearchTarget::BuiltIn(body) => Message::Read {
                            body,
                            return_to_search: true,
                        },
                        SearchTarget::Registry(index) => Message::OpenRegistryWidget {
                            index,
                            return_to: RegistryReturn::DocsSearch,
                        },
                    }
                })),
        )
        .into()
}

pub fn article(body: &'static str, return_to_search: bool) -> Element {
    let footer = if return_to_search {
        "Scroll to read · Esc search"
    } else {
        "Scroll to read · Esc playground"
    };
    Frame::new()
        .border(true)
        .title(body.lines().next().unwrap_or("Widget reference"))
        .padding((0, 1))
        .footer_left(footer)
        .child(
            DocumentView::new(body.split_once('\n').map_or(body, |(_, text)| text.trim()))
                .markdown()
                .wrap(true)
                .focusable(true)
                .scrollbar(true)
                .key("guide"),
        )
        .into()
}
