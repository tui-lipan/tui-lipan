//! Follow images through a rewrap that also pushes rows out of history.
//!
//! The engine reports where a cell went, but nothing about one it evicted. An image can lose its
//! top-left cell that way and still have rows left, so the text under it is laid out at the new
//! width here first. The nearest row the engine did keep then tells how far above the oldest
//! retained line the image now starts.

use super::engine::{Cell, CellAttrs, CellRead, NativeEngine, TrackedPoint};
use crate::widgets::terminal::graphics::PlacementSpan;

/// A cell's row and column at the new width. Rows count from an arbitrary start.
type Landing = (usize, usize);

/// A cell on a line under an image, which can outlast the image's own top-left cell.
struct Followed {
    line: usize,
    column: usize,
    landing_row: usize,
}

struct Anchor {
    span: PlacementSpan,
    landing: Option<Landing>,
    /// The end of the lines laid out together with this anchor.
    traced_to: usize,
}

pub(super) struct ImageRewrap {
    anchors: Vec<Anchor>,
    /// At most one cell per line, in line order.
    lines: Vec<Followed>,
}

impl ImageRewrap {
    /// Lay out the text under `spans` for a resize to `cols` columns.
    ///
    /// `prompt_line` is where the shell prompt starts that the engine erases before the rewrap.
    pub(super) fn new(
        engine: &mut NativeEngine,
        spans: Vec<PlacementSpan>,
        cols: usize,
        prompt_line: Option<usize>,
    ) -> Self {
        let mut rewrap = Self {
            anchors: spans
                .into_iter()
                .map(|span| Anchor {
                    span,
                    landing: None,
                    traced_to: 0,
                })
                .collect(),
            lines: Vec::new(),
        };
        let mut primary: Vec<usize> = (0..rewrap.anchors.len())
            .filter(|&i| !rewrap.anchors[i].span.alt_screen)
            .collect();
        if cols != engine.columns() && !primary.is_empty() {
            primary.sort_by_key(|&i| (rewrap.anchors[i].span.line, rewrap.anchors[i].span.col));
            engine.with_primary_screen(|engine| rewrap.trace(engine, &primary, cols, prompt_line));
        }
        rewrap
    }

    /// The cells the engine has to follow: every anchor, then those on the lines below.
    pub(super) fn points(&self) -> Vec<TrackedPoint> {
        let anchors = self.anchors.iter().map(|anchor| TrackedPoint {
            absolute_line: anchor.span.line,
            column: anchor.span.col,
            alt_screen: anchor.span.alt_screen,
        });
        let lines = self.lines.iter().map(|cell| TrackedPoint {
            absolute_line: cell.line,
            column: cell.column as u16,
            alt_screen: false,
        });
        anchors.chain(lines).collect()
    }

    /// Where each anchor went, given what the engine reported for [`Self::points`]. A negative
    /// line is that many rows above the oldest retained one.
    pub(super) fn landings(&self, relocated: &[Option<(usize, u16)>]) -> Vec<Option<(i64, u16)>> {
        let (anchors, lines) = relocated.split_at(self.anchors.len());
        let kept: Vec<_> = self
            .lines
            .iter()
            .zip(lines)
            .filter_map(|(cell, landed)| landed.map(|(line, _)| (cell, line)))
            .collect();
        self.anchors
            .iter()
            .zip(anchors)
            .map(|(anchor, landed)| {
                if let Some((line, col)) = *landed {
                    return Some((line as i64, col));
                }
                let (row, col) = anchor.landing?;
                let next = kept.partition_point(|(cell, _)| cell.line < anchor.span.line);
                let (cell, line) = kept.get(next)?;
                if cell.line >= anchor.traced_to {
                    return None;
                }
                let above = cell.landing_row as i64 - row as i64;
                // Eviction can cut a wrapped line in two. Its rest then wraps from the cut, but
                // the row with the anchor is gone all the same.
                Some(((*line as i64 - above).min(-1), col as u16))
            })
            .collect()
    }

    /// Lay out the lines from each anchor down to the first one below its image. `primary` holds
    /// the anchors on the primary screen from top to bottom.
    fn trace(
        &mut self,
        engine: &NativeEngine,
        primary: &[usize],
        cols: usize,
        prompt_line: Option<usize>,
    ) {
        let bottom = engine.history_size() + engine.screen_lines() - 1;
        let last = prompt_line.map_or(bottom, |line| line.min(bottom));
        // The engine drops blank lines at the bottom to make room, down to the cursor and the last
        // cell it follows. Following one of those lines would change how the text is laid out.
        let cursor = engine.history_size() + engine.cursor().line.max(0) as usize;
        let lowest = primary.last().map_or(0, |&i| self.anchors[i].span.line);
        let kept = cursor.max(lowest);
        let (mut next, mut at) = (0, (0, 0));
        let mut line_row = 0;
        let mut pending = primary.iter().copied().peekable();
        for &index in primary {
            let span = self.anchors[index].span;
            // An image of one row goes with its anchor.
            if span.rows == 1 {
                continue;
            }
            if span.line >= next {
                // Where a cell lands depends on the whole wrapped line before it.
                let mut first = span.line;
                while first > next && engine.row_wrapped(first - 1) {
                    first -= 1;
                }
                if first > next {
                    at = (at.0 + 1, 0);
                }
                next = first;
            }
            while next <= last
                && self.anchors[index]
                    .landing
                    .is_none_or(|(row, _)| line_row < row + usize::from(span.rows))
            {
                line_row = at.0;
                let mut marks = Vec::new();
                while let Some(i) = pending.next_if(|&i| self.anchors[i].span.line <= next) {
                    if self.anchors[i].span.line == next {
                        marks.push(i);
                    }
                }
                let erased = prompt_line == Some(next);
                self.trace_line(engine, next, cols, (next <= kept, erased), &marks, &mut at);
                next += 1;
            }
            self.anchors[index].traced_to = next;
        }
    }

    /// Lay out one line from `at`, noting where the anchors in `marks` and a cell to follow land.
    fn trace_line(
        &mut self,
        engine: &NativeEngine,
        line: usize,
        cols: usize,
        (kept, erased): (bool, bool),
        marks: &[usize],
        at: &mut Landing,
    ) {
        let row = engine.row(line);
        let cells = row.cells();
        let blank = Cell::default();
        let used = if row.wrapped() {
            cells.len()
        } else {
            cells
                .iter()
                .rposition(|cell| *cell != blank)
                .map_or(0, |last| last + 1)
        };
        // The last cell of the text outlasts the others. A blank that continues a wrapped line
        // could take a row of its own if followed, and the end of an erased prompt is blank.
        let follow = if used == 0 {
            (kept && at.1 == 0).then_some(0)
        } else {
            Some(if erased { 0 } else { used - 1 })
        };
        let column = |anchor: &Anchor| usize::from(anchor.span.col).min(cells.len() - 1);
        let marked = marks.last().map_or(0, |&i| column(&self.anchors[i]) + 1);
        let len = used.max(marked).max(usize::from(follow.is_some()));
        let mut marks = marks.iter().copied().peekable();
        for (x, cell) in cells.iter().enumerate().take(len) {
            // The blank left at the margin when a wide character moves to the next row belongs to
            // the old width.
            let padding = cols > 1 && cell.attrs().contains(CellAttrs::LEADING_WIDE_CHAR_SPACER);
            let wide = cols > 1 && cell.attrs().contains(CellAttrs::WIDE_CHAR);
            if !padding && at.1 + usize::from(wide) >= cols {
                *at = (at.0 + 1, 0);
            }
            if follow == Some(x) {
                self.lines.push(Followed {
                    line,
                    column: x,
                    landing_row: at.0,
                });
            }
            while let Some(i) = marks.next_if(|&i| column(&self.anchors[i]) == x) {
                self.anchors[i].landing = Some((at.0, at.1.min(cols - 1)));
            }
            if !padding {
                at.1 += 1;
            }
        }
        if !row.wrapped() {
            *at = (at.0 + 1, 0);
        }
    }
}
