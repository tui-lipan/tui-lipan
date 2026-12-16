//! A wide base must be visible immediately, but the next scalar may
//! request text presentation. Keep only the cells a provisional second
//! column can displace. A scroll can lose at most one row.
use super::super::{ModeFlags, State};
use super::{Cell, CellAttrs, Grid, Prefix, Saved};
use smallvec::SmallVec;

pub(in super::super) struct Recovery {
    base: char,
    pen: Cell,
    x: usize,
    y: usize,
    before: Before,
}

enum Before {
    Suppressed,
    Cells {
        y: usize,
        start: usize,
        cells: SmallVec<[Cell; 4]>,
        wrapped: bool,
    },
    Scroll {
        lost: Option<Saved>,
        offset: usize,
        padding: bool,
    },
}

impl Grid {
    fn before_write(&self, x: usize, y: usize, save_suffix: bool) -> Before {
        // A write can split a wide pair at either end. In insert mode
        // the entire suffix shifts, including the cut at the margin.
        let start = x.saturating_sub(1);
        let end = if save_suffix {
            self.cols
        } else {
            (x + 3).min(self.cols)
        };
        Before::Cells {
            y,
            start,
            cells: self.line(y)[start..end].iter().cloned().collect(),
            wrapped: self.live[y].wrapped,
        }
    }

    fn before_scroll(&self, top: usize) -> Before {
        let lost = if top != 0 || self.history.len() == self.limit {
            let at = if top == 0 {
                0
            } else {
                self.history.len() + top
            };
            let mut lost = Saved::default();
            lost.write(&self.row(at), self.wrapped(at));
            Some(lost)
        } else {
            None
        };
        Before::Scroll {
            lost,
            offset: self.offset,
            padding: top > 0
                && self.line(top - 1)[self.cols - 1].flags
                    & CellAttrs::LEADING_WIDE_CHAR_SPACER.bits()
                    != 0,
        }
    }

    fn undo_scroll(&mut self, top: usize, bottom: usize, lost: Option<Saved>) {
        let row = if top == 0 && self.limit > 0 {
            let row = self.history.pop_back();
            if let Some(oldest) = lost {
                self.history.push_front(oldest);
            }
            self.prefix = Prefix::default();
            self.predictor = None;
            row
        } else {
            lost
        };
        if let Some(row) = row {
            self.live.remove(bottom - 1);
            self.live
                .insert(top, row.decode(self.cols, &self.dictionary));
        }
    }
}

impl State {
    pub(in super::super) fn remember_wide(&mut self, base: char) {
        let grid = &self.screen.grid;
        let (x, y) = (grid.x, grid.y);
        let before = if x + 1 < grid.cols {
            // The common case only needs the live cell. Its spacer
            // can be cleared in place when it displaced nothing.
            if !self.insert
                && grid.line(y)[x + 1] == Cell::default()
                && !(x + 2 == grid.cols && grid.live[y].wrapped)
            {
                return;
            }
            grid.before_write(x, y, self.insert)
        } else if grid.cols == 1 || !self.flags.contains(ModeFlags::LINE_WRAP) {
            Before::Suppressed
        } else if y + 1 == self.bottom {
            grid.before_scroll(self.top)
        } else {
            // Below the scrolling region, index can stay on the
            // same row. The margin and destination may then overlap.
            let destination = (y + 1).min(grid.rows - 1);
            grid.before_write(0, destination, destination == y)
        };
        self.width_recovery = Some(Box::new(Recovery {
            base,
            pen: self.screen.pen.clone(),
            x,
            y,
            before,
        }));
    }

    pub(in super::super) fn restore_wide(&mut self, recovery: Recovery) -> (char, Cell) {
        let grid = &mut self.screen.grid;
        let Recovery {
            base,
            pen,
            x,
            y,
            before,
        } = recovery;
        match before {
            Before::Suppressed => {}
            Before::Cells {
                y,
                start,
                cells,
                wrapped,
            } => {
                let end = start + cells.len();
                grid.line_mut(y)[start..end].clone_from_slice(&cells);
                grid.set_wrapped(y, wrapped);
                self.damage
                    .add_row(y + grid.offset, start, end - 1, grid.rows);
            }
            Before::Scroll {
                lost,
                offset,
                padding,
            } => {
                if self.top == 0 && lost.is_some() && !self.flags.contains(ModeFlags::ALT_SCREEN) {
                    // Retract an eviction still in this dispatch. An
                    // observer may already have consumed an earlier one.
                    self.step.evicted = self.step.evicted.saturating_sub(1);
                }
                grid.undo_scroll(self.top, self.bottom, lost);
                grid.offset = offset;
                if padding {
                    let last = grid.cols - 1;
                    grid.line_mut(self.top - 1)[last].flags |=
                        CellAttrs::LEADING_WIDE_CHAR_SPACER.bits();
                }
                self.damage.mark_full();
            }
        }
        grid.x = x;
        grid.y = y;
        grid.pending_wrap = false;
        (base, pen)
    }
}
