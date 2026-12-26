//! Offline search over the same widget guides published by the library.

use crate::playground::{Message, Playground};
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

pub fn search(ctx: &Context<Playground>) -> Element {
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
                .items(topics(GUIDES))
                .placeholder("Search widgets and guides")
                .on_activate(ctx.link().callback(|event: SearchEvent<&'static str>| {
                    Message::Read {
                        body: event.item.value,
                        return_to_search: true,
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
