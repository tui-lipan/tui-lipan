use super::{Overflow, Text};
use crate::utils::spans::{display_width, spans_width};

/// Split `&[Span]` on embedded `\n` characters into logical lines.
pub(crate) use crate::utils::spans::split_spans_on_newlines;

pub fn measure_text_constrained(text: &Text, max_w: Option<u16>) -> (u16, u16) {
    measure_text_within(text, max_w, u16::MAX)
}

/// Once a line overflows, the width is known and every logical line
/// contributes at least one visual row. Reconciliation can then stop at
/// the allocated height. Intrinsic layout still needs the full count.
pub(super) fn measure_text_within(text: &Text, max_w: Option<u16>, max_h: u16) -> (u16, u16) {
    let wrap_width = if matches!(text.presentation.overflow, Overflow::Wrap | Overflow::Auto) {
        max_w
    } else {
        None
    };

    if wrap_width == Some(0) {
        return (0, max_h.min(1));
    }

    // Count logical lines from borrowed slices. A newline can fall anywhere
    // inside a styled span, and the next span continues its final line.
    let multiline = text.spans.iter().any(|span| span.content.contains('\n'));
    let (mut width, mut height) = (0usize, 1usize);
    if multiline {
        let mut current = 0;
        // The first overflowing line fixes the reported width at the budget.
        // Leave the remaining lines to the wrapper instead of scanning twice.
        'measure: for span in &text.spans {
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
        width = spans_width(&text.spans);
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
                && text
                    .spans
                    .iter()
                    .flat_map(|span| span.content.matches('\n'))
                    .take(breaks)
                    .count()
                    == breaks
            {
                return (budget, max_h);
            }
            split_spans_on_newlines(&text.spans)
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
            count(&text.spans)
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
