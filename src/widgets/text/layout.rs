use super::{Overflow, Text};
use crate::utils::spans::{display_width, spans_width};

/// Split `&[Span]` on embedded `\n` characters into logical lines.
pub(crate) use crate::utils::spans::split_spans_on_newlines;

/// Count logical lines and columns together. Only ASCII and independent
/// two-column letters are additive here. A combining mark, variation selector
/// or other unrecognized scalar sends the whole span back to grapheme
/// measurement, including the preceding base.
fn measure_simple_lines(text: &str, wrap_width: Option<u16>) -> Option<(usize, usize)> {
    let budget = wrap_width.map_or(usize::MAX, usize::from);
    let mut bytes = text.as_bytes();
    let mut height = 1;
    let mut width = 0;
    let mut row = 0;
    loop {
        while let Some(chunk) = bytes.first_chunk::<8>() {
            let word = u64::from_le_bytes(*chunk);
            // Find the first byte outside 0x20..=0x7e. Subtraction flags
            // low controls, addition flags DEL, and the original high bits
            // flag non-ASCII. Only the first flag matters, so a borrow or
            // carry into a later byte is harmless.
            let flags = (word
                | word.wrapping_sub(0x2020_2020_2020_2020)
                | word.wrapping_add(0x0101_0101_0101_0101))
                & 0x8080_8080_8080_8080;
            if flags != 0 {
                let n = flags.trailing_zeros() as usize / 8;
                row += n;
                bytes = &bytes[n..];
                break;
            }
            row += 8;
            bytes = &bytes[8..];
        }
        let Some(&next) = bytes.first() else {
            break;
        };
        if next == b'\n' {
            if row > budget {
                return None;
            }
            height += 1;
            width = width.max(row);
            row = 0;
        } else if next.is_ascii() {
            row += usize::from(!next.is_ascii_control());
        } else {
            let mut tail = &text[text.len() - bytes.len()..];
            loop {
                if !crate::style::ansi::is_cjk_double_width(tail.get(..3)?) {
                    return None;
                }
                row += 2;
                tail = &tail[3..];
                if tail.as_bytes().first().is_none_or(u8::is_ascii) {
                    break;
                }
            }
            bytes = tail.as_bytes();
            continue;
        }
        bytes = &bytes[1..];
    }
    (row <= budget).then_some((width.max(row), height))
}

pub fn measure_text_constrained(text: &Text, max_w: Option<u16>) -> (u16, u16) {
    measure_text_within(text, max_w, u16::MAX)
}

/// Once a line overflows, the width is known and every logical line
/// contributes at least one visual row. Reconciliation can then stop at
/// the allocated height. Intrinsic layout still needs the full count.
pub(super) fn measure_text_within(text: &Text, max_w: Option<u16>, max_h: u16) -> (u16, u16) {
    text.with_spans(|spans| measure_spans(spans, text.presentation.overflow, max_w, max_h))
}

fn measure_spans(
    spans: &[crate::style::Span],
    overflow: Overflow,
    max_w: Option<u16>,
    max_h: u16,
) -> (u16, u16) {
    let wrap_width = if matches!(overflow, Overflow::Wrap | Overflow::Auto) {
        max_w
    } else {
        None
    };
    // Small labels are cheap to measure directly. Keep zero-width wrapping
    // and lines that need word breaking on the general path.
    if let [span] = spans
        && span.content.len() >= 64
        && wrap_width != Some(0)
        && let Some((width, height)) = measure_simple_lines(&span.content, wrap_width)
    {
        return (
            width.min(usize::from(max_w.unwrap_or(u16::MAX))) as u16,
            height.min(usize::from(u16::MAX)) as u16,
        );
    }

    if wrap_width == Some(0) {
        return (0, max_h.min(1));
    }

    // Count logical lines from borrowed slices. A newline can fall anywhere
    // inside a styled span, and the next span continues its final line.
    let multiline = spans.iter().any(|span| span.content.contains('\n'));
    let (mut width, mut height) = (0usize, 1usize);
    if multiline {
        let mut current = 0;
        // The first overflowing line fixes the reported width at the budget.
        // Leave the remaining lines to the wrapper instead of scanning twice.
        'measure: for span in spans {
            for (index, part) in span.content.split('\n').enumerate() {
                if index > 0 {
                    width = width.max(current);
                    current = 0;
                    height += 1;
                }
                current += display_width(part);
                if wrap_width.is_some_and(|budget| current > usize::from(budget)) {
                    break 'measure;
                }
            }
        }
        width = width.max(current);
    } else {
        width = spans_width(spans);
    }

    // Only the word wrapper needs materialized spans for individual lines.
    if let Some(budget) = wrap_width
        && width > usize::from(budget)
    {
        let count = |line: &[crate::style::Span]| {
            crate::utils::text::count_wrapped_lines_for_budgets(line, budget, budget)
        };
        height = if multiline {
            // The first row needs no newline, including when the last
            // line is empty. Span boundaries alone never start a new row.
            let breaks = usize::from(max_h.saturating_sub(1));
            if max_h != u16::MAX
                && spans
                    .iter()
                    .flat_map(|span| span.content.matches('\n'))
                    .take(breaks)
                    .count()
                    == breaks
            {
                return (budget, max_h);
            }
            split_spans_on_newlines(spans)
                .iter()
                .map(|line| {
                    if spans_width(line) > usize::from(budget) {
                        count(line)
                    } else {
                        1
                    }
                })
                .sum()
        } else {
            count(spans)
        };
    }

    let width = width.min(usize::from(max_w.unwrap_or(u16::MAX)));
    (width as u16, height.min(usize::from(max_h)) as u16)
}

#[cfg(test)]
mod tests {
    use crate::style::Span;
    use crate::widgets::{Overflow, Text};

    use super::{measure_text_constrained, measure_text_within};

    #[test]
    fn measures_newlines_across_span_boundaries() {
        let text = Text::from_spans([Span::from("ab"), Span::from("\ncd")]);
        assert_eq!(measure_text_constrained(&text, None), (2, 2));

        let mixed = Text::from_spans([Span::from("a\n界"), Span::from("bc\n\n")]);
        assert_eq!(measure_text_constrained(&mixed, Some(4)), (4, 4));
        assert_eq!(measure_text_constrained(&mixed, Some(3)), (3, 5));
        // The wider second line determines auto width even below the clip.
        // Above four rows the wrapped continuation also affects auto height.
        assert_eq!(measure_text_within(&mixed, Some(8), 1), (4, 1));
        assert_eq!(measure_text_within(&mixed, Some(3), 1), (3, 1));
        assert_eq!(measure_text_within(&mixed, Some(3), 4), (3, 4));
        assert_eq!(measure_text_within(&mixed, Some(3), 6), (3, 5));
        assert_eq!(measure_text_within(&mixed, Some(3), 0), (3, 0));
        assert_eq!(measure_text_constrained(&mixed, Some(0)), (0, 1));
        assert_eq!(
            measure_text_constrained(&mixed.overflow(Overflow::Clip), Some(0)),
            (0, 4)
        );
    }

    #[test]
    fn measurement_skips_control_characters() {
        let text = Text::new("a\0\u{7}b");
        assert_eq!(measure_text_constrained(&text, None), (2, 1));
    }

    #[test]
    fn wraps_across_span_boundaries_without_flattening() {
        let text =
            Text::from_spans([Span::from("hello "), Span::from("world")]).overflow(Overflow::Wrap);
        assert_eq!(measure_text_constrained(&text, Some(8)), (8, 2));
    }

    #[test]
    fn measures_long_lines_across_ascii_and_wide_boundaries() {
        // Shift controls, wide letters, and newlines through every byte
        // position in a machine word. Empty lines include the trailing one.
        for offset in 0..8 {
            let prefix = " ".repeat(offset);
            let line = format!("{prefix}1234567\t完了\x7fあ한\r\n\n");
            let text = Text::new(line.repeat(5));
            let width = 15 + offset as u16;
            assert_eq!(measure_text_constrained(&text, None), (width, 11));
            assert_eq!(measure_text_constrained(&text, Some(width)), (width, 11));
            assert_eq!(
                measure_text_constrained(&text, Some(width - 1)),
                (width - 1, 16)
            );
            assert_eq!(
                measure_text_constrained(&text.overflow(Overflow::Clip), Some(5)),
                (5, 11)
            );
        }
        let empty = Text::new("\n".repeat(80));
        assert_eq!(measure_text_constrained(&empty, Some(0)), (0, 1));
        assert_eq!(
            measure_text_constrained(&empty.overflow(Overflow::Clip), Some(0)),
            (0, 81)
        );
    }

    #[test]
    fn measures_clusters_and_wrapping_after_long_ascii_prefix() {
        let prefix = "abc\n".repeat(20);
        for tail in ["日本語", "a\u{301}👩‍💻界", "ab✈\u{fe0f}c", "你好\u{301}"] {
            let content = format!("{prefix}{tail}");
            let text = Text::new(content.clone());
            // A second span keeps the original grapheme and word wrapping
            // rules while preserving exactly the same logical text.
            let styled = Text::from_spans([Span::new(content), Span::default()]);
            for width in [None, Some(8), Some(4), Some(2), Some(1)] {
                assert_eq!(
                    measure_text_constrained(&text, width),
                    measure_text_constrained(&styled, width),
                    "tail {tail:?} at {width:?}"
                );
            }
        }
    }

    #[test]
    fn wraps_at_slash_break_char() {
        let text = Text::new("foo/bar/baz").overflow(Overflow::Wrap);
        // "foo/" (4) on line 1, "bar/" (4) on line 2, "baz" (3) on line 3
        assert_eq!(measure_text_constrained(&text, Some(5)), (5, 3));
    }

    #[test]
    fn wraps_at_dot_break_char() {
        let text = Text::new("src.widgets.text").overflow(Overflow::Wrap);
        // "src." (4), "widgets." (8 > 6 → new line), "text" (4 > 6-8? → new line)
        // width=6: "src." (4) fits, "widget" would be 4+8=12>6 → wrap
        //   line 1: "src." (4)
        //   line 2: "widgets." (8 > 6 → force-break: "widget" (6), then "s." (2))
        //   line 3: "s." wait...
        // Actually: segments are "src." (4), "widgets." (8), "text" (4)
        // line 1: "src." (4), try "widgets." → 4+8=12 > 6, wrap
        // line 2: "widgets." (8 > 6) → force break: 8-6=2 remainder, count+=1
        //   so line 2 takes 6 chars, line 3 takes 2 chars
        // line 3: "s." (2), try "text" → 2+4=6 ≤ 6
        // line 3: "s.text" (6)
        // Total: 3 lines
        assert_eq!(measure_text_constrained(&text, Some(6)), (6, 3));
    }

    #[test]
    fn long_word_force_breaks() {
        let text = Text::new("abcdefghij").overflow(Overflow::Wrap);
        // 10 chars, width 4 → 3 lines (4+4+2)
        assert_eq!(measure_text_constrained(&text, Some(4)), (4, 3));
    }

    #[test]
    fn wraps_wide_characters_correctly() {
        // Each CJK char is 2 columns wide
        // "你好世界" = 4 chars × 2 cols = 8 columns
        let text = Text::new("你好世界").overflow(Overflow::Wrap);
        // At width 5: "你好" (4 cols) fits, "世界" (4 cols) wraps → 2 lines
        assert_eq!(measure_text_constrained(&text, Some(5)), (5, 2));
        // At width 3: "你" (2 cols) fits, "好" (2 cols) wraps, "世" (2) wraps, "界" (2) wraps → 4 lines
        assert_eq!(measure_text_constrained(&text, Some(3)), (3, 4));
    }
}
