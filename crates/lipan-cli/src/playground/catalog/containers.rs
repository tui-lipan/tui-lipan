use tui_lipan::prelude::*;

use super::{WidgetId, WidgetMeta, choice::ChoiceDemo, indent};

pub(super) const VSTACK: WidgetMeta = WidgetMeta {
    id: WidgetId::VStack,
    name: "VStack",
    category: "Layout",
    summary: "Arrange steps in a column with a gap between rows",
    keywords: "vertical stack gap column spacing",
    create: || {
        ChoiceDemo::boxed(
            ("Middle step", "Test"),
            "Row gap",
            &["1 cell", "2 cells"],
            &[1, 2],
            7,
            |step, gap| {
                VStack::new()
                    .gap(gap)
                    .child(Text::new("Build"))
                    .child(Text::new(step))
                    .child(Text::new("Deploy"))
                    .into()
            },
            |step, gap| {
                format!(
                    r#"VStack::new()
    .gap({gap})
    .child(Text::new("Build"))
    .child(Text::new({step:?}))
    .child(Text::new("Deploy"))"#
                )
            },
        )
    },
};

pub(super) const HSTACK: WidgetMeta = WidgetMeta {
    id: WidgetId::HStack,
    name: "HStack",
    category: "Layout",
    summary: "Distribute space between items in a row",
    keywords: "horizontal stack row justify alignment",
    create: || {
        ChoiceDemo::boxed(
            ("Page", "Inbox"),
            "Justify",
            &["Between", "Center", "End"],
            &[Justify::SpaceBetween, Justify::Center, Justify::End],
            3,
            |page, justify| {
                HStack::new()
                    .justify(justify)
                    .gap(1)
                    .child(Text::new("Back"))
                    .child(Text::new(page))
                    .child(Text::new("Next"))
                    .into()
            },
            |page, justify| {
                format!(
                    r#"HStack::new()
    .justify(Justify::{justify:?})
    .gap(1)
    .child(Text::new("Back"))
    .child(Text::new({page:?}))
    .child(Text::new("Next"))"#
                )
            },
        )
    },
};

pub(super) const ZSTACK: WidgetMeta = WidgetMeta {
    id: WidgetId::ZStack,
    name: "ZStack",
    category: "Layout",
    summary: "Layer a status over a framed panel",
    keywords: "overlay stack layer position foreground",
    create: || {
        ChoiceDemo::boxed(
            ("Status", "Paused"),
            "Position",
            &["Middle", "Top", "Bottom"],
            &[Justify::Center, Justify::Start, Justify::End],
            6,
            |status, position| {
                ZStack::new()
                    .child(Frame::new().title("Playback"))
                    .child(
                        VStack::new()
                            .padding(1)
                            .align(Align::Center)
                            .justify(position)
                            .child(Text::new(status)),
                    )
                    .into()
            },
            |status, position| {
                format!(
                    r#"ZStack::new()
    .child(Frame::new().title("Playback"))
    .child(VStack::new()
        .padding(1)
        .align(Align::Center)
        .justify(Justify::{position:?})
        .child(Text::new({status:?})))"#
                )
            },
        )
    },
};

pub(super) const CANVAS: WidgetMeta = WidgetMeta {
    id: WidgetId::Canvas,
    name: "Canvas",
    category: "Layout",
    summary: "Place a marker at a local cell coordinate",
    keywords: "absolute position rectangle coordinates x y",
    create: || {
        ChoiceDemo::boxed(
            ("Marker", "● Station"),
            "Column",
            &["4", "8", "12"],
            &[4, 8, 12],
            4,
            |marker, x| {
                Canvas::new()
                    .child_at(
                        Rect {
                            x: 0,
                            y: 0,
                            w: 12,
                            h: 1,
                        },
                        Text::new("Start"),
                    )
                    .child_at(
                        Rect {
                            x,
                            y: 2,
                            w: 16,
                            h: 1,
                        },
                        Text::new(marker),
                    )
                    .into()
            },
            |marker, x| {
                format!(
                    r#"Canvas::new()
    .child_at(Rect {{ x: 0, y: 0, w: 12, h: 1 }},
        Text::new("Start"))
    .child_at(Rect {{ x: {x}, y: 2, w: 16, h: 1 }},
        Text::new({marker:?}))"#
                )
            },
        )
    },
};

pub(super) const GRID: WidgetMeta = WidgetMeta {
    id: WidgetId::Grid,
    name: "Grid",
    category: "Layout",
    summary: "Lay out six cells in equal-width columns",
    keywords: "columns rows grid tracks flex",
    create: || {
        ChoiceDemo::boxed(
            ("First cell", "Mon"),
            "Columns",
            &["3", "2", "1"],
            &[3, 2, 1],
            6,
            |first, columns| {
                Grid::new()
                    .columns(vec![Length::Flex(1); columns])
                    .child(Text::new(first))
                    .child(Text::new("Tue"))
                    .child(Text::new("Wed"))
                    .child(Text::new("Thu"))
                    .child(Text::new("Fri"))
                    .child(Text::new("Sat"))
                    .into()
            },
            |first, columns| {
                format!(
                    r#"Grid::new()
    .columns([Length::Flex(1); {columns}])
    .child(Text::new({first:?}))
    .child(Text::new("Tue"))
    .child(Text::new("Wed"))
    .child(Text::new("Thu"))
    .child(Text::new("Fri"))
    .child(Text::new("Sat"))"#
                )
            },
        )
    },
};

pub(super) const FLOW: WidgetMeta = WidgetMeta {
    id: WidgetId::Flow,
    name: "Flow",
    category: "Layout",
    summary: "Wrap tags to fit a row and count hidden tags",
    keywords: "wrap chips tags max rows overflow",
    create: || {
        ChoiceDemo::boxed(
            ("First tag", "rust"),
            "Row limit",
            &["2", "1", "3"],
            &[2, 1, 3],
            5,
            |first, rows| {
                HStack::new()
                    .child(
                        Flow::new()
                            .width(Length::Px(20))
                            .gap(1)
                            .max_rows(rows)
                            .children(
                                [
                                    first, "terminal", "layout", "input", "themes", "widgets",
                                    "docs",
                                ]
                                .into_iter()
                                .map(|tag| Text::new(tag).into()),
                            ),
                    )
                    .into()
            },
            |first, rows| {
                format!(
                    r#"HStack::new().child(
    Flow::new()
        .width(Length::Px(20))
        .gap(1)
        .max_rows({rows})
        .children([{first:?}, "terminal", "layout", "input",
            "themes", "widgets", "docs"]
            .into_iter().map(|tag| Text::new(tag).into()))
)"#
                )
            },
        )
    },
};

fn numbered_rows(prefix: &str) -> ScrollView {
    ScrollView::new().children((1..=64).map(|i| Text::new(format!("{prefix} {i:02}")).into()))
}

fn numbered_rows_code(prefix: &str) -> String {
    format!(
        r#"ScrollView::new()
    .children((1..=64).map(|i|
        Text::new(format!("{{}} {{i:02}}", {prefix:?})).into()))"#
    )
}

pub(super) const SCROLL_VIEW: WidgetMeta = WidgetMeta {
    id: WidgetId::ScrollView,
    name: "ScrollView",
    category: "Layout",
    summary: "Browse numbered rows with an embedded scrollbar",
    keywords: "list scrolling wheel offset viewport",
    create: || {
        ChoiceDemo::boxed(
            ("Row prefix", "Task"),
            "Offset",
            &["8", "16", "32"],
            &[8, 16, 32],
            6,
            |prefix, offset| numbered_rows(prefix).scrollbar(true).offset(offset).into(),
            |prefix, offset| {
                format!(
                    "{}\n    .scrollbar(true)\n    .offset({offset})",
                    numbered_rows_code(prefix)
                )
            },
        )
    },
};

pub(super) const SCROLLBAR: WidgetMeta = WidgetMeta {
    id: WidgetId::Scrollbar,
    name: "Scrollbar",
    category: "Layout",
    summary: "Drag a detached scrollbar linked to a keyed view",
    keywords: "scroll track thumb linked target key",
    create: || {
        ChoiceDemo::boxed(
            ("Row prefix", "Event"),
            "Thumb",
            &["Diamond", "Circle", "Hash"],
            &['◆', '●', '#'],
            6,
            |prefix, thumb| {
                HStack::new()
                    .child(numbered_rows(prefix).key("events"))
                    .child(Scrollbar::new("events").config(ScrollbarConfig::new().thumb(thumb)))
                    .into()
            },
            |prefix, thumb| {
                format!(
                    r#"HStack::new()
    .child(
{}.key("events"))
    .child(Scrollbar::new("events")
        .config(ScrollbarConfig::new().thumb({thumb:?})))"#,
                    indent(&numbered_rows_code(prefix), 8)
                )
            },
        )
    },
};

fn route(destination: &str) -> String {
    format!("Market -------- Bridge -------- Station ------- {destination}")
}

pub(super) const PAN_VIEW: WidgetMeta = WidgetMeta {
    id: WidgetId::PanView,
    name: "PanView",
    category: "Layout",
    summary: "Drag a wide route through a narrow viewport",
    keywords: "pan scroll viewport width horizontal",
    create: || {
        ChoiceDemo::boxed(
            ("Destination", "Harbor"),
            "Width",
            &["22", "16", "32"],
            &[22, 16, 32],
            3,
            |destination, width| {
                HStack::new()
                    .child(
                        PanView::new()
                            .width(Length::Px(width))
                            .child(Text::new(route(destination))),
                    )
                    .into()
            },
            |destination, width| {
                let route = route(destination);
                format!(
                    r#"HStack::new().child(
    PanView::new()
        .width(Length::Px({width}))
        .child(Text::new({route:?}))
)"#
                )
            },
        )
    },
};

pub(super) const CENTER: WidgetMeta = WidgetMeta {
    id: WidgetId::Center,
    name: "Center",
    category: "Layout",
    summary: "Center a panel at a fraction of the available width",
    keywords: "center position align percent width",
    create: || {
        ChoiceDemo::boxed(
            ("Message", "Ready"),
            "Width",
            &["50%", "75%", "100%"],
            &[50, 75, 100],
            5,
            |message, percent| {
                Center::new()
                    .width(Size::Percent(percent))
                    .height(Size::Fixed(3))
                    .child(Frame::new().child(Text::new(message)))
                    .into()
            },
            |message, percent| {
                format!(
                    r#"Center::new()
    .width(Size::Percent({percent}))
    .height(Size::Fixed(3))
    .child(Frame::new().child(Text::new({message:?})))"#
                )
            },
        )
    },
};

pub(super) const CENTER_PIN: WidgetMeta = WidgetMeta {
    id: WidgetId::CenterPin,
    name: "CenterPin",
    category: "Layout",
    summary: "Keep a prompt centered as its header grows",
    keywords: "center pin top bottom regions header footer",
    create: || {
        ChoiceDemo::boxed(
            ("Prompt", "Choose a file"),
            "Header rows",
            &["1", "2", "3"],
            &[1, 2, 3],
            7,
            |prompt, rows| {
                CenterPin::new()
                    .top(
                        VStack::new()
                            .children((1..=rows).map(|i| Text::new(format!("Folder {i}")).into())),
                    )
                    .center(Text::new(prompt))
                    .bottom(
                        VStack::new()
                            .justify(Justify::End)
                            .child(Text::new("Recent files")),
                    )
                    .into()
            },
            |prompt, rows| {
                format!(
                    r#"CenterPin::new()
    .top(VStack::new().children((1..={rows}).map(|i|
        Text::new(format!("Folder {{i}}")).into())))
    .center(Text::new({prompt:?}))
    .bottom(VStack::new()
        .justify(Justify::End)
        .child(Text::new("Recent files")))"#
                )
            },
        )
    },
};

pub(super) const SPACER: WidgetMeta = WidgetMeta {
    id: WidgetId::Spacer,
    name: "Spacer",
    category: "Layout",
    summary: "Push a status away from its label with empty space",
    keywords: "flex gap fixed spacer width percent",
    create: || {
        ChoiceDemo::boxed(
            ("Status", "Online"),
            "Gap",
            &["4 cells", "25%", "50%"],
            &[Length::Px(4), Length::Percent(25), Length::Percent(50)],
            3,
            |status, gap| {
                HStack::new()
                    .child(Text::new("Server"))
                    .child(Spacer::new().width(gap))
                    .child(Text::new(status))
                    .into()
            },
            |status, gap| {
                format!(
                    r#"HStack::new()
    .child(Text::new("Server"))
    .child(Spacer::new().width(Length::{gap:?}))
    .child(Text::new({status:?}))"#
                )
            },
        )
    },
};
