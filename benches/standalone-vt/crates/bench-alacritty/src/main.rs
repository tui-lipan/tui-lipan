//! Standalone benchmark runner for `alacritty_terminal` 0.26.0.

use alacritty_terminal::event::VoidListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::test::TermSize;
use alacritty_terminal::term::{Config, Term, TermDamage, TermMode};
use standalone_vt_common::canonical::{
    ATTR_BOLD, ATTR_DIM, ATTR_HIDDEN, ATTR_INVERSE, ATTR_ITALIC, ATTR_STRIKEOUT, ATTR_UNDERLINE,
    ATTR_WIDE, ATTR_WIDE_SPACER, CanonicalCell, CanonicalColor, CanonicalCursor, ViewportMirror,
    hash_combining_chars,
};
use standalone_vt_common::runner::{VtEngine, run_cli};
use vte::ansi::{Color, NamedColor, Processor, StdSyncHandler};

struct AlacrittyEngine {
    term: Term<VoidListener>,
    processor: Processor<StdSyncHandler>,
    damage_scratch: Vec<(usize, usize, usize)>,
}

#[inline]
fn map_color(c: Color) -> CanonicalColor {
    match c {
        Color::Indexed(idx) => CanonicalColor::Indexed(idx),
        Color::Spec(rgb) => CanonicalColor::Rgb(rgb.r, rgb.g, rgb.b),
        Color::Named(named) => match named {
            NamedColor::Black => CanonicalColor::Indexed(0),
            NamedColor::Red => CanonicalColor::Indexed(1),
            NamedColor::Green => CanonicalColor::Indexed(2),
            NamedColor::Yellow => CanonicalColor::Indexed(3),
            NamedColor::Blue => CanonicalColor::Indexed(4),
            NamedColor::Magenta => CanonicalColor::Indexed(5),
            NamedColor::Cyan => CanonicalColor::Indexed(6),
            NamedColor::White => CanonicalColor::Indexed(7),
            NamedColor::BrightBlack => CanonicalColor::Indexed(8),
            NamedColor::BrightRed => CanonicalColor::Indexed(9),
            NamedColor::BrightGreen => CanonicalColor::Indexed(10),
            NamedColor::BrightYellow => CanonicalColor::Indexed(11),
            NamedColor::BrightBlue => CanonicalColor::Indexed(12),
            NamedColor::BrightMagenta => CanonicalColor::Indexed(13),
            NamedColor::BrightCyan => CanonicalColor::Indexed(14),
            NamedColor::BrightWhite => CanonicalColor::Indexed(15),
            _ => CanonicalColor::Default,
        },
    }
}

#[inline]
fn map_cell(cell: &Cell) -> CanonicalCell {
    let f = cell.flags;
    let mut attrs = 0u16;
    if f.contains(Flags::BOLD) {
        attrs |= ATTR_BOLD;
    }
    if f.contains(Flags::ITALIC) {
        attrs |= ATTR_ITALIC;
    }
    if f.intersects(Flags::ALL_UNDERLINES) {
        attrs |= ATTR_UNDERLINE;
    }
    if f.contains(Flags::DIM) {
        attrs |= ATTR_DIM;
    }
    if f.contains(Flags::INVERSE) {
        attrs |= ATTR_INVERSE;
    }
    if f.contains(Flags::STRIKEOUT) {
        attrs |= ATTR_STRIKEOUT;
    }
    if f.contains(Flags::HIDDEN) {
        attrs |= ATTR_HIDDEN;
    }
    if f.contains(Flags::WIDE_CHAR) {
        attrs |= ATTR_WIDE;
    }
    if f.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
        attrs |= ATTR_WIDE_SPACER;
    }
    let combining_hash = cell.zerowidth().map_or(0, hash_combining_chars);
    CanonicalCell::new(
        cell.c,
        combining_hash,
        attrs,
        map_color(cell.fg),
        map_color(cell.bg),
    )
}

impl VtEngine for AlacrittyEngine {
    const NAME: &'static str = "alacritty_terminal";
    const VERSION: &'static str = "0.26.0";
    const SUPPORTS_MODE_2027: bool = false;
    const SUPPORTS_IDLE_COMPRESS: bool = false;

    fn new(rows: u16, cols: u16, history: usize) -> Self {
        let config = Config {
            scrolling_history: history,
            ..Config::default()
        };
        let size = TermSize::new(usize::from(cols), usize::from(rows));
        Self {
            term: Term::new(config, &size, VoidListener),
            processor: Processor::new(),
            damage_scratch: Vec::with_capacity(usize::from(rows)),
        }
    }

    #[inline]
    fn feed(&mut self, bytes: &[u8]) {
        self.processor.advance(&mut self.term, bytes);
    }

    fn resize(&mut self, rows: u16, cols: u16) {
        self.term
            .resize(TermSize::new(usize::from(cols), usize::from(rows)));
    }

    fn history_size(&self) -> usize {
        self.term.grid().history_size()
    }

    fn cursor(&self) -> CanonicalCursor {
        let p = self.term.grid().cursor.point;
        CanonicalCursor {
            row: p.line.0.max(0) as usize,
            col: p.column.0,
            visible: self.term.mode().contains(TermMode::SHOW_CURSOR),
        }
    }

    fn extract_text(&self) -> String {
        let grid = self.term.grid();
        let hist = grid.history_size() as i32;
        let rows = grid.screen_lines() as i32;
        let cols = grid.columns();
        self.term.bounds_to_string(
            Point::new(Line(-hist), Column(0)),
            Point::new(Line(rows - 1), Column(cols.saturating_sub(1))),
        )
    }

    fn read_full_viewport(&mut self, mirror: &mut ViewportMirror) {
        let grid = self.term.grid();
        let rows = grid.screen_lines().min(mirror.rows);
        let cols = grid.columns().min(mirror.cols);
        for y in 0..rows {
            let src = &grid[Line(y as i32)];
            let dst = mirror.row_mut(y);
            for (x, d) in dst.iter_mut().enumerate().take(cols) {
                *d = map_cell(&src[Column(x)]);
            }
        }
        mirror.cursor = self.cursor();
    }

    fn sync_damaged_viewport(&mut self, mirror: &mut ViewportMirror) -> usize {
        let mut full = false;
        self.damage_scratch.clear();
        match self.term.damage() {
            TermDamage::Full => full = true,
            TermDamage::Partial(iter) => {
                for line in iter {
                    self.damage_scratch.push((line.line, line.left, line.right));
                }
            }
        }
        self.term.reset_damage();
        let touched = if full {
            self.read_full_viewport(mirror);
            return self.term.grid().screen_lines().min(mirror.rows);
        } else {
            let grid = self.term.grid();
            let cols = grid.columns().min(mirror.cols);
            let mut count = 0usize;
            for &(y, left, right) in &self.damage_scratch {
                if y >= mirror.rows || cols == 0 {
                    continue;
                }
                let src = &grid[Line(y as i32)];
                let dst = mirror.row_mut(y);
                let l = left.min(cols - 1);
                let r = right.min(cols - 1);
                for x in l..=r {
                    dst[x] = map_cell(&src[Column(x)]);
                }
                count += 1;
            }
            count
        };
        mirror.cursor = self.cursor();
        touched
    }

    fn reset_damage(&mut self) {
        self.term.reset_damage();
    }
}

fn main() {
    run_cli::<AlacrittyEngine>();
}

#[cfg(test)]
mod tests {
    use super::*;
    use standalone_vt_common::expected::{
        check_app_expected, check_lines_match, expected_styled_viewport,
    };
    use standalone_vt_common::workloads::{
        APP_RECORDINGS, DEFAULT_COLS, DEFAULT_ROWS, build_resize_workload, default_corpus_dir,
        find_resize_spec, load_corpus_file, styled_viewport_line,
    };

    #[test]
    fn styled_viewport_matches_independent_expected() {
        let mut eng = AlacrittyEngine::new(DEFAULT_ROWS, DEFAULT_COLS, 200);
        for y in 0..usize::from(DEFAULT_ROWS) {
            eng.feed(styled_viewport_line(y).as_bytes());
        }
        eng.feed(b"\x1b[1;1H");
        let mut mirror = ViewportMirror::new(usize::from(DEFAULT_ROWS), usize::from(DEFAULT_COLS));
        eng.read_full_viewport(&mut mirror);
        let expected = expected_styled_viewport(0, 0);
        assert_eq!(mirror.first_diff(&expected), None);
    }

    #[test]
    fn incremental_damage_matches_fresh_viewport() {
        let mut eng = AlacrittyEngine::new(DEFAULT_ROWS, DEFAULT_COLS, 200);
        for y in 0..usize::from(DEFAULT_ROWS) {
            eng.feed(styled_viewport_line(y).as_bytes());
        }
        let mut mirror = ViewportMirror::new(usize::from(DEFAULT_ROWS), usize::from(DEFAULT_COLS));
        eng.read_full_viewport(&mut mirror);
        eng.reset_damage();
        for i in 0..50 {
            let row = 1 + (i * 7) % 39;
            eng.feed(format!("\x1b[40;1H\x1b[Kline {row:02}\x1b[{row};2H").as_bytes());
            let _ = eng.sync_damaged_viewport(&mut mirror);
        }
        let mut fresh = ViewportMirror::new(usize::from(DEFAULT_ROWS), usize::from(DEFAULT_COLS));
        eng.read_full_viewport(&mut fresh);
        assert_eq!(mirror.first_diff(&fresh), None);
    }

    #[test]
    fn corpus_recordings_and_non_2027_resize_match_expected() {
        let corpus = default_corpus_dir();
        for rec in APP_RECORDINGS {
            let bytes = load_corpus_file(&corpus, rec.filename);
            let mut eng = AlacrittyEngine::new(rec.rows, rec.cols, rec.history);
            eng.feed(&bytes);
            assert!(
                check_app_expected(rec.id, &eng.extract_text()).is_ok(),
                "corpus check failed for {}",
                rec.id
            );
        }
        for id in ["resize-ascii-10k", "resize-styled-10k", "resize-cjk-10k"] {
            let mut spec = find_resize_spec(id);
            spec.line_count = 120;
            let (bytes, expected) = build_resize_workload(spec);
            let mut eng = AlacrittyEngine::new(spec.rows, spec.start_cols, spec.history_limit);
            eng.feed(&bytes);
            eng.resize(spec.rows, spec.narrow_cols);
            eng.resize(spec.rows, spec.start_cols);
            assert!(
                check_lines_match(&eng.extract_text(), &expected, true).is_ok(),
                "resize roundtrip failed for {id}"
            );
        }
    }
}
