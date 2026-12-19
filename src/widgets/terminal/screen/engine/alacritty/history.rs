//! The terminal edits its live grid and a small tail of history. Older primary
//! rows are immutable between resizes. Keep them outside the dense grid and
//! return a row of native cells only when a reader actually asks for one.
use std::borrow::Cow;
use std::collections::VecDeque;

use super::{CellFlags, Column, Dimensions, Line, Scroll, TermCell};
use alacritty_terminal::grid::Grid;

// Always leave the immediately preceding row editable (wide-character repair).
// Keep a few more screens dense for small scrolls and short-lived panes.
pub(super) const RECENT: usize = 256;

#[derive(Default)]
pub(super) struct History {
    rows: VecDeque<SavedRow>,
    /// Portion of the primary viewport's offset beyond the dense grid.
    pub(super) offset: usize,
}

impl History {
    pub(super) fn len(&self) -> usize {
        self.rows.len()
    }

    pub(super) fn row(&self, index: usize, columns: usize) -> Cow<'_, [TermCell]> {
        self.rows[index].cells(columns)
    }

    pub(super) fn wrapped(&self, index: usize, columns: usize) -> bool {
        self.rows[index].wrapped(columns)
    }

    /// Trailing default cells are implicit. Width changes can leave this
    /// prefix untouched if every stored row already fits without wrapping.
    pub(super) fn fits(&self, columns: usize) -> bool {
        self.rows.iter().all(|row| match row {
            SavedRow::Text { text, runs } => {
                text.len() <= columns
                    && runs
                        .last()
                        .is_none_or(|run| !run.template.flags.contains(CellFlags::WRAPLINE))
            }
            SavedRow::Dense(_) => false,
        })
    }

    /// Keep the newest rows in Alacritty's own ring. Its history limit can be
    /// lowered without changing the viewport cells or moving the retained rows.
    pub(super) fn settle(
        &mut self,
        grid: &mut Grid<TermCell>,
        limit: usize,
        capacity: usize,
    ) -> usize {
        let count = grid.history_size();
        let keep = RECENT.min(limit);
        let dropped = (self.len() + count).saturating_sub(limit);
        let old = dropped.min(self.len());
        // Recycle the outgoing line for the common steady-state case.
        let mut reuse = if old == 1 {
            self.rows.pop_front()
        } else {
            self.rows.drain(..old);
            None
        };

        let start = grid.topmost_line().0 + (dropped - old) as i32;
        for line in start..-(keep as i32) {
            self.rows
                .push_back(SavedRow::new(&grid[Line(line)][Column(0)..], reuse.take()));
        }
        self.offset = (self.offset + grid.display_offset().saturating_sub(keep)).min(self.len());
        grid.update_history(keep);
        grid.update_history(capacity);
        dropped
    }

    /// Reflow and prompt relocation use the original emulator algorithms.
    /// Reconstitute their input in order, including wrap markers and extras.
    pub(super) fn restore(&mut self, grid: &mut Grid<TermCell>, capacity: usize) {
        if self.rows.is_empty() {
            return;
        }
        let count = self.len() + grid.history_size();
        grid.update_history(count);
        grid.initialize_all();
        grid.update_history(capacity);
        let top = grid.topmost_line().0;
        for (i, row) in self.rows.drain(..).enumerate() {
            let target = &mut grid[Line(top + i as i32)][Column(0)..];
            row.write(target);
        }
        grid.scroll_display(Scroll::Delta(std::mem::take(&mut self.offset) as i32));
    }
}

// One Unicode scalar per column, including wide spacers. Extras preserve
// combining text, hyperlinks and underline colors. Gaps use default cells.
enum SavedRow {
    Text { text: String, runs: Vec<Run> },
    Dense(Box<[TermCell]>),
}

struct Run {
    start: u16,
    end: u16,
    template: TermCell,
}

impl SavedRow {
    fn new(cells: &[TermCell], reuse: Option<Self>) -> Self {
        let blank = TermCell::default();
        let end = cells.iter().rposition(|c| c != &blank).map_or(0, |i| i + 1);
        let (mut text, mut runs) = match reuse {
            Some(Self::Text { text, runs }) => (text, runs),
            _ => (String::with_capacity(end + 4), Vec::new()),
        };
        text.clear();
        runs.clear();
        let mut start = 0;
        while start < end {
            let first = &cells[start];
            let mut next = start;
            for cell in &cells[start..end] {
                if cell.flags != first.flags
                    || cell.fg != first.fg
                    || cell.bg != first.bg
                    || cell.extra != first.extra
                {
                    break;
                }
                text.push(cell.c);
                next += 1;
            }
            if first.flags != blank.flags
                || first.fg != blank.fg
                || first.bg != blank.bg
                || first.extra.is_some()
            {
                runs.push(Run {
                    start: start as u16,
                    end: next as u16,
                    template: first.clone(),
                });
                if runs.capacity() * size_of::<Run>() + text.capacity() >= size_of_val(cells) {
                    return Self::Dense(cells.into());
                }
            }
            start = next;
        }
        Self::Text { text, runs }
    }

    fn cells(&self, columns: usize) -> Cow<'_, [TermCell]> {
        if let Self::Dense(cells) = self {
            return Cow::Borrowed(cells);
        }
        let mut cells = vec![TermCell::default(); columns];
        self.write(&mut cells);
        Cow::Owned(cells)
    }

    fn write(&self, cells: &mut [TermCell]) {
        match self {
            Self::Text { text, runs } => {
                for run in runs {
                    cells[run.start as usize..run.end as usize].fill(run.template.clone());
                }
                for (cell, c) in cells.iter_mut().zip(text.chars()) {
                    cell.c = c;
                }
            }
            Self::Dense(row) => cells.clone_from_slice(row),
        }
    }

    fn wrapped(&self, columns: usize) -> bool {
        match self {
            Self::Text { runs, .. } => runs.last().is_some_and(|run| {
                run.end as usize == columns && run.template.flags.contains(CellFlags::WRAPLINE)
            }),
            Self::Dense(row) => row
                .last()
                .is_some_and(|cell| cell.flags.contains(CellFlags::WRAPLINE)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        AlacrittyEngine, CellView, EngineConfig, EngineCursorShape, EngineCursorStyle,
        ResizeRequest, RowRead, TerminalEngine, TransparentWrapper,
    };
    use super::*;
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::term::{Config, Term, test::TermSize};
    use alacritty_terminal::vte::ansi::{Processor, StdSyncHandler};

    fn engine(limit: usize) -> AlacrittyEngine {
        AlacrittyEngine::new(EngineConfig {
            rows: 8,
            cols: 40,
            scrollback: limit,
            default_cursor_style: EngineCursorStyle {
                shape: EngineCursorShape::Block,
                blinking: false,
            },
        })
    }

    fn compare(engine: &AlacrittyEngine, dense: &Term<VoidListener>) {
        assert_eq!(engine.history_size(), dense.history_size());
        assert_eq!(engine.display_offset(), dense.grid().display_offset());
        assert_eq!(engine.term.grid().cursor.point, dense.grid().cursor.point);
        for absolute in 0..dense.total_lines() {
            let row = &dense.grid()[Line(dense.topmost_line().0 + absolute as i32)];
            assert_eq!(
                CellView::peel_slice(engine.row(absolute).cells()),
                &row[Column(0)..],
                "line {absolute}"
            );
            assert_eq!(
                engine.row_wrapped(absolute),
                row.last().unwrap().flags.contains(CellFlags::WRAPLINE)
            );
        }
    }

    #[test]
    fn history_matches_dense_grid_through_eviction_reflow_and_alt_screen() {
        let limit = 650;
        let mut engine = engine(limit);
        let mut dense = Term::new(
            Config {
                scrolling_history: limit,
                ..Config::default()
            },
            &TermSize::new(40, 8),
            VoidListener,
        );
        let mut parser = Processor::<StdSyncHandler>::new();
        let log = (0..490).map(|i| format!(
            "\x1b[32m{i}\x1b[0m\t\x1b]8;id=a;https://example.test/\x07e\u{301}東京\x1b]8;;\x07\r\n"
        )).collect::<String>();
        for (text, offset, columns) in [
            (log.as_str(), 390, 40),
            ("\x1b[5Sscroll\r\n", 400, 40),
            ("\x1b[?1049hfull screen\x1b[4;12H👩‍💻", 0, 35),
            ("\x1b[?1049l", 400, 35),
            ("\x1b[4:3;58:2::1:2:3munderlined\x1b[0m\r\n", 398, 12),
            ("\x1b[2J", 300, 40),
            (log.as_str(), 600, 40),
            ("more\r\n", 649, 36),
            ("last\r\n", 650, 40),
            ("\x1b[3J", 0, 40),
            (log.as_str(), 300, 40),
            ("\x1bc", 0, 40),
        ] {
            engine.advance(text.as_bytes());
            parser.advance(&mut dense, text.as_bytes());
            compare(&engine, &dense);
            engine.scroll_display_to(offset);
            dense.scroll_display(Scroll::Bottom);
            dense.scroll_display(Scroll::Delta(offset as i32));
            compare(&engine, &dense);
            if engine.columns() != columns {
                engine.resize(ResizeRequest {
                    rows: 8,
                    cols: columns as u16,
                    prompt: None,
                    track: None,
                });
                dense.resize(TermSize::new(columns, 8));
                compare(&engine, &dense);
            }
        }
    }
}
