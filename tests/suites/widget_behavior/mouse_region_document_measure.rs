//! Regression coverage for `MouseRegion` wrapping a formatted `DocumentView`
//! whose markdown spacing removes source blank lines (`heading_after: Never`).

use tui_lipan::TestBackend;
use tui_lipan::prelude::*;
use tui_lipan::style::{Edge, Rect};
use tui_lipan::{
    DecorationGlyph, DocumentView, EdgeDecoration, MarkdownSpacing, Modal, ScrollView,
    SourceSpacing,
};

struct TranscriptApp {
    wrap_in_mouse_region: bool,
}

impl Component for TranscriptApp {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        let spacing = MarkdownSpacing {
            heading_after: SourceSpacing::Never,
            ..MarkdownSpacing::BALANCED
        };

        // Raw source has 7 lines (two headings each followed by a blank line).
        // With `heading_after: Never`, the two blank lines after headings are
        // removed, leaving 5 formatted visual lines at wide widths:
        //   0: "First Heading"
        //   1: "Paragraph one."
        //   2: "" (blank before Second Heading)
        //   3: "Second Heading"
        //   4: "Paragraph two."
        let markdown = "# First Heading\n\nParagraph one.\n\n## Second Heading\n\nParagraph two.";

        let body = Frame::new()
            .border(false)
            .decoration(EdgeDecoration::new(Edge::Left).glyph(DecorationGlyph::Custom('│')))
            .padding((0, 1, 0, 1))
            .height(Length::Auto)
            .child(
                VStack::new()
                    .height(Length::Auto)
                    .child(
                        HStack::new()
                            .height(Length::Px(1))
                            .child(Text::new("Assistant")),
                    )
                    .child(
                        DocumentView::new(markdown)
                            .markdown_spacing(spacing)
                            .wrap(true)
                            .border(false)
                            .scrollbar(false)
                            .h_scrollbar(false)
                            .focusable(false)
                            .height(Length::Auto)
                            .key("doc"),
                    )
                    .child(Text::new("footer-label").height(Length::Px(1))),
            );

        let wrapped: Element = if self.wrap_in_mouse_region {
            MouseRegion::new().child(body).key("msg-region")
        } else {
            body.key("msg-body")
        };

        let message_row = VStack::new()
            .height(Length::Auto)
            .padding((0, 0, 0, 2))
            .child(wrapped)
            .key("msg-1");

        let next_row = Text::new("NEXT_MESSAGE").height(Length::Px(1)).key("msg-2");

        let scroll = ScrollView::new()
            .height(Length::Auto)
            .gap(1)
            .child(message_row)
            .child(next_row);

        let modal = Modal::new()
            .width(Length::Px(60))
            .height(Length::Px(20))
            .child(scroll);

        ZStack::new().child(Spacer::new()).child(modal).into()
    }
}

fn render_transcript(wrap_in_mouse_region: bool) -> (String, u16, u16, i16) {
    let mut backend = TestBackend::new(TranscriptApp {
        wrap_in_mouse_region,
    });
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 80,
        h: 24,
    });
    backend.render();

    let rendered = backend.capture_frame().plain_text();
    let msg1_h = backend
        .rect_of_key(&Key::from("msg-1"))
        .expect("msg-1 rect")
        .h;
    let doc_h = backend.rect_of_key(&Key::from("doc")).expect("doc rect").h;
    let msg2_y = backend
        .rect_of_key(&Key::from("msg-2"))
        .expect("msg-2 rect")
        .y;
    (rendered, msg1_h, doc_h, msg2_y)
}

#[test]
fn mouse_region_around_formatted_markdown_document_matches_drawn_height() {
    let (without_str, without_msg1_h, without_doc_h, without_msg2_y) = render_transcript(false);
    let (with_str, with_msg1_h, with_doc_h, with_msg2_y) = render_transcript(true);

    // 1 header + 5 formatted markdown rows + 1 footer = 7 rows (not 9 from raw lines).
    assert_eq!(without_doc_h, 5);
    assert_eq!(without_msg1_h, 7);

    assert_eq!(
        with_doc_h, without_doc_h,
        "DocumentView height should not change inside MouseRegion"
    );
    assert_eq!(
        with_msg1_h, without_msg1_h,
        "MouseRegion must not inflate formatted DocumentView message height with trailing blank rows"
    );
    assert_eq!(
        with_msg2_y, without_msg2_y,
        "Following ScrollView item must sit at the exact same row with or without MouseRegion"
    );
    assert_eq!(
        with_str, without_str,
        "Rendered output with MouseRegion must match output without MouseRegion"
    );
}

struct NarrowWrapApp;

impl Component for NarrowWrapApp {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        let region = MouseRegion::new()
            .child(
                VStack::new().height(Length::Auto).child(
                    Text::new("alpha beta gamma delta epsilon zeta")
                        .overflow(Overflow::Wrap)
                        .height(Length::Auto),
                ),
            )
            .max_width(Length::Px(12))
            .key("wrapped-region");

        VStack::new().align(Align::Center).child(region).into()
    }
}

#[test]
fn mouse_region_wrapper_respects_max_width_without_freezing_unwrapped_min_width() {
    let mut backend = TestBackend::new(NarrowWrapApp);
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 10,
    });
    backend.render();

    let rect = backend
        .rect_of_key(&Key::from("wrapped-region"))
        .expect("wrapped-region rect");
    assert_eq!(rect.w, 12);
    assert!(
        rect.h > 1,
        "text should wrap across multiple rows at width 12"
    );
}
