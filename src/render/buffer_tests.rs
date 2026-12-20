//! Presentation contracts across the grid and the framework.
use super::buffer::Buffer;
use super::layout::Rect;
use super::style::{Color, Modifier, Style};
use super::text::Span;
use std::ops::Range;

#[test]
fn hosted_damage_includes_edits_in_and_around_padded_rows() {
    use crate::app::presentation::Presentation;
    use crate::host::{Damage, PixelSize, PresentOutcome, RowDamage};

    let area = Rect::new(0, 0, 48, 1);
    let mut scratch = Buffer::empty(area);
    let mut host = Presentation::default();
    let mut paint = |text: &str, bg, edit: fn(&mut Buffer), expected: Option<Range<u16>>| {
        scratch.reset();

        scratch.replace_ascii_row(
            Rect::new(2, 0, 36, 1),
            Style::default().bg(bg),
            [Span::raw(text)],
        );
        edit(&mut scratch);
        scratch.normalize(area);
        host.exchange_host_frame(&mut scratch);
        let frame = host
            .frame(
                PixelSize {
                    width: 8,
                    height: 16,
                },
                None,
            )
            .unwrap();
        if let Some(columns) = expected {
            assert_eq!(
                frame.surfaces[0].damage,
                Damage::Rows(&[RowDamage { row: 0, columns }])
            );
        }
        let generation = frame.generation;
        host.presented(generation, PresentOutcome::Presented)
            .unwrap();
    };
    paint("ab", Color::Blue, |_| {}, None);
    paint(
        "ab",
        Color::Blue,
        |b| b[(42, 0)].transparent = true,
        Some(42..43),
    );
    paint(
        "ab",
        Color::Blue,
        |b| b[(0, 0)].transparent = true,
        Some(0..43),
    );
    paint("ab", Color::Red, |_| {}, Some(0..38));
    // A cell effect can widen the final letter into the first padding cell.
    paint(
        "ab",
        Color::Red,
        |b| {
            b[(3, 0)].set_symbol("界");
        },
        Some(3..5),
    );
    paint("ab", Color::Red, |_| {}, Some(3..5));
    paint(
        "ab",
        Color::Red,
        |b| b[(15, 0)].transparent = true,
        Some(15..16),
    );

    // The text and its padding can form a single styled run. Compare
    // all bytes, including changes in the middle and at the right edge.
    paint("ab", Color::Red, |_| {}, Some(15..16));
    paint("abcdefghijklmnopqrstuv", Color::Red, |_| {}, Some(4..24));
    paint("abcdefghijkXmnopqrstuv", Color::Red, |_| {}, Some(13..14));
    paint("abcdefghijkXmnopqrstuv", Color::Blue, |_| {}, Some(2..38));
    paint("abcdefghijkXmnopqrstu", Color::Blue, |_| {}, Some(23..24));
    paint(
        "abcdefghijkXmnopqrstu",
        Color::Blue,
        |b| b[(12, 0)].transparent = true,
        Some(12..13),
    );
}

#[test]
fn padded_label_damage_includes_style_and_overlaid_cells() {
    use crate::backend::terminal::{Terminal, TestBackend};

    let area = Rect::new(0, 0, 40, 1);
    let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
    let ink = Style::default().fg(Color::Green);
    let background = Style::default().bg(Color::Blue);
    // Both recycled grids see the label, then it changes without moving.
    // Overlays touch the prefix and padding separately before disappearing.
    for (text, style, overlay) in [
        ("alpha", ink, None),
        ("alpha", ink, None),
        ("delta", ink, None),
        ("bravo", ink, None),
        ("bravo", ink.add_modifier(Modifier::BOLD), None),
        ("bravo", ink, Some(2)),
        ("bravo", ink, Some(18)),
        ("bravo", ink, None),
        ("bravo", ink, None),
    ] {
        terminal
            .draw(|frame| {
                frame.fill_blank(area, background);
                frame.write_ascii(0, 0, text, style);
                if let Some(x) = overlay {
                    if x == 2 {
                        frame.buffer_mut()[(x, 0)].set_char('!');
                    } else {
                        frame.buffer_mut().set_string(x, 0, "!", Style::default());
                    }
                }
            })
            .unwrap();
        let mut expected = Buffer::empty(area);
        expected.set_style(area, background);
        expected.set_string(0, 0, text, style);
        if let Some(x) = overlay {
            expected[(x, 0)].set_char('!');
        }
        assert_eq!(terminal.backend().buffer(), &expected);
    }
}
