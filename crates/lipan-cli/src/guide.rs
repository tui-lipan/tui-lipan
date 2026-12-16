//! Offline search over the same widget guides published by the library.

use crate::playground::{Message, Playground};
use tui_lipan::prelude::*;

const GUIDES: &[&str] = &[
    include_str!("../../../docs/widgets/index.md"),
    include_str!("../../../docs/widgets/layout.md"),
    include_str!("../../../docs/widgets/data.md"),
    include_str!("../../../docs/widgets/display.md"),
    include_str!("../../../docs/widgets/input.md"),
    include_str!("../../../docs/widgets/feedback.md"),
    include_str!("../../../docs/widgets/tabs.md"),
    include_str!("../../../docs/widgets/overlays.md"),
    include_str!("../../../docs/widgets/diagrams.md"),
    include_str!("../../../docs/widgets/terminal.md"),
];

#[derive(Default)]
pub enum Page {
    #[default]
    Demo,
    Search,
    Article(&'static str),
}

fn topics() -> impl Iterator<Item = SearchItem<&'static str>> {
    GUIDES
        .iter()
        .flat_map(|guide| guide.split("\n## ").skip(1))
        .chain(std::iter::once(
            include_str!("../../../docs/widgets/custom.md").trim_start_matches("# "),
        ))
        .filter_map(|section| {
            let (title, _) = section.split_once('\n')?;
            let label = title.split(" *(").next()?.split(" →").next()?;
            Some(SearchItem::new(label, section.trim()))
        })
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
                .items(topics())
                .placeholder("Search widgets and guides")
                .on_activate(
                    ctx.link().callback(|event: SearchEvent<&'static str>| {
                        Message::Read(event.item.value)
                    }),
                ),
        )
        .into()
}

pub fn article(body: &'static str) -> Element {
    Frame::new()
        .border(true)
        .title(body.lines().next().unwrap_or("Widget reference"))
        .padding((0, 1))
        .footer_left("Scroll to read · Esc search")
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
