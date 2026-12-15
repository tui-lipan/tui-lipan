//! Decoration policy for composition and embedded terminal cells.
use crate::capture::UnderlineStyle;
#[cfg(feature = "terminal-core")]
use crate::render::buffer::Buffer;
use crate::render::buffer::Cell;
use crate::render::style::{Color, Modifier};

pub(crate) fn same_terminal_decoration(left: &Cell, right: &Cell) -> bool {
    left.modifier == right.modifier
        && left.terminal_underline_color() == right.terminal_underline_color()
}

pub(crate) fn copy_decoration(cell: &mut Cell, from: &Cell) {
    cell.modifier = from.modifier;
    cell.underline = from.underline;
    cell.underline_color = from.underline_color;
    cell.pane_color = from.pane_color;
}

pub(crate) fn inherit_underline_color(cell: &mut Cell, from: &Cell) {
    if cell.underline_color == Color::Reset
        || (cell.pane_color && from.terminal_underline_color() != Color::Reset)
    {
        cell.underline_color = from.underline_color;
        cell.pane_color = from.pane_color;
    }
}

pub(crate) fn is_undecorated_for_terminal(cell: &Cell) -> bool {
    cell.modifier.is_empty() && cell.terminal_underline_color() == Color::Reset
}

pub(crate) fn clear_modifiers(cell: &mut Cell) {
    cell.underline_color = cell.terminal_underline_color();
    cell.pane_color = false;
    cell.underline = UnderlineStyle::Single;
    cell.modifier = Modifier::empty();
}

pub(crate) fn detach(cell: &mut Cell) {
    cell.link = None;
}

#[cfg(feature = "terminal-core")]
pub(crate) fn underline(
    buffer: &mut Buffer,
    row: u16,
    columns: std::ops::Range<u16>,
    shape: UnderlineStyle,
    color: Option<Color>,
) {
    for x in columns {
        if let Some(cell) = buffer.cell_mut((x, row))
            && cell.modifier.contains(Modifier::UNDERLINED)
        {
            cell.underline = shape;
            if let Some(color) = color
                && cell.terminal_underline_color() == Color::Reset
            {
                cell.underline_color = color;
                cell.pane_color = true;
            }
        }
    }
}

#[cfg(feature = "terminal-core")]
pub(crate) fn link(
    buffer: &mut Buffer,
    row: u16,
    columns: std::ops::Range<u16>,
    link: crate::host::Hyperlink,
) {
    let link = std::sync::Arc::new(link);
    for x in columns {
        if let Some(cell) = buffer.cell_mut((x, row)) {
            cell.link = Some(link.clone());
        }
    }
}

#[cfg(all(test, feature = "terminal-core"))]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;
    use crate::core::element::Element;
    use crate::core::node::NodeTree;
    use crate::host::CellGrid;
    use crate::layout::LayoutEngine;
    use crate::render::capture_render::{
        CaptureInteraction, RenderedBuffer, render_to_buffer_with_interaction,
    };
    use crate::style::{Color, Length, Rect, Span, Style};
    use crate::widgets::{Terminal, TerminalDecoration, TerminalScreen, Text, ZStack};

    const VIEWPORT: Rect = Rect {
        x: 0,
        y: 0,
        w: 12,
        h: 2,
    };

    fn paint(root: Element) -> RenderedBuffer {
        let mut tree = NodeTree::new();
        LayoutEngine::reconcile_with_focus(&mut tree, &root, VIEWPORT, None);
        render_to_buffer_with_interaction(&tree, VIEWPORT, CaptureInteraction::default(), 0, None)
    }

    fn pane(output: &str) -> Terminal {
        let mut screen = TerminalScreen::new(VIEWPORT.h, VIEWPORT.w, 0);
        screen.process_bytes(output.as_bytes());
        Terminal::new()
            .border(false)
            .screen(Rc::new(RefCell::new(screen)))
    }

    /// Every underline shape and color, and a link, over plain, wide and blank cells.
    const DECORATED: &str = "\x1b[4:2ma\x1b[4:3;58;5;1mb界\x1b[4:4m \x1b[4:5;58;2;1;2;3mc\x1b[0m\
         \x1b]8;;https://e.com\x1b\\li k\x1b]8;;\x1b\\";
    /// The same, as a terminal is sent it.
    const PLAIN: &str = "\x1b[4ma\x1b[4mb界 c\x1b[0mli k";

    #[test]
    fn a_pane_keeps_what_a_terminal_is_not_sent() {
        let decorated = paint(pane(DECORATED).into());
        let plain = paint(pane(PLAIN).into());
        assert_ne!(decorated.buffer, plain.buffer);
        assert!(
            crate::backend::terminal::changes(Some(&plain.buffer), &decorated.buffer)
                .next()
                .is_none()
        );

        let grid = CellGrid::new(&decorated.buffer);
        let underlines: Vec<_> = grid
            .row(0)
            .take(7)
            .map(|cell| (cell.modifiers().underline, cell.underline_color()))
            .collect();
        let curly = (Some(UnderlineStyle::Curly), Color::Red);
        assert_eq!(
            underlines,
            [
                (Some(UnderlineStyle::Double), Color::Reset),
                curly,
                curly,
                underlines[3],
                (Some(UnderlineStyle::Dotted), Color::Red),
                (Some(UnderlineStyle::Dashed), Color::Rgb(1, 2, 3)),
                (None, Color::Reset),
            ]
        );
        assert_eq!(grid.row(0).map(|cell| cell.width()).nth(2), Some(2));
        assert!(
            grid.row(0)
                .nth(3)
                .is_some_and(|cell| cell.is_continuation())
        );
        let linked: String = grid
            .row(0)
            .filter(|cell| {
                cell.hyperlink()
                    .is_some_and(|link| link.uri() == "https://e.com")
            })
            .map(|cell| cell.symbol())
            .collect();
        assert_eq!(linked, "li k");
    }

    #[test]
    fn what_paints_over_a_pane_takes_its_place() {
        let covered = |over: Text| {
            paint(
                ZStack::new()
                    .child(pane(DECORATED))
                    .child(over.width(Length::Px(12)).height(Length::Px(1)))
                    .into(),
            )
        };
        let opaque = covered(Text::new("xxxxxxxxxxxx").style(Style::new().bg(Color::Blue)));
        let grid = CellGrid::new(&opaque.buffer);
        assert!(grid.row(0).all(|cell| cell.hyperlink().is_none()));

        // An underline of its own replaces the program's, shape and all.
        let over = Style::new()
            .bg(Color::Blue)
            .underline()
            .underline_color(Color::Green);
        let underlined = covered(Text::new("xxxxxxxxxxxx").style(over));
        let grid = CellGrid::new(&underlined.buffer);
        assert!(grid.row(0).all(|cell| {
            cell.modifiers().underline == Some(UnderlineStyle::Single)
                && cell.underline_color() == Color::Green
        }));
    }

    #[test]
    fn a_label_over_the_tail_of_a_positioned_terminal_glyph_survives() {
        // A combining mark selects positioned cells for this row.
        let over = crate::widgets::Canvas::new().child_at(
            Rect {
                x: 1,
                y: 0,
                w: 1,
                h: 1,
            },
            Text::new("x"),
        );
        let rendered = paint(ZStack::new().child(pane("界e\u{301}")).child(over).into());
        let row: String = CellGrid::new(&rendered.buffer)
            .row(0)
            .take(3)
            .map(|cell| cell.symbol())
            .collect();
        assert_eq!(row, " xe\u{301}");
    }

    #[test]
    fn decorations_take_underlines_and_links_along_with_their_text() {
        let decorated = paint(
            pane("ab\x1b[4:3m\x1b]8;;https://e.com\x1b\\cd界fg\x1b]8;;\x1b\\\x1b[0m")
                .decorations(vec![
                    TerminalDecoration::label(0, 3, Span::new("++")),
                    TerminalDecoration::overlay(0, 5, Span::new("-")),
                ])
                .into(),
        );
        let grid = CellGrid::new(&decorated.buffer);
        let curly: String = grid
            .row(0)
            .filter(|cell| cell.modifiers().underline == Some(UnderlineStyle::Curly))
            .map(|cell| cell.symbol())
            .collect();
        assert_eq!(curly, "cdfg", "{:?}", grid.row(0).collect::<Vec<_>>());
        let linked: String = grid
            .row(0)
            .filter(|cell| cell.hyperlink().is_some())
            .map(|cell| cell.symbol())
            .collect();
        assert_eq!(linked, "cdfg");
    }
}
