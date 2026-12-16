//! Standalone benchmark runner for `rio-vt` 0.5.32.

use rio_vt::ansi::CursorShape;
use rio_vt::config::colors::{AnsiColor, NamedColor};
use rio_vt::crosswords::grid::Dimensions;
use rio_vt::crosswords::pos::{Column, Line, Pos};
use rio_vt::crosswords::square::Square;
use rio_vt::crosswords::style::StyleFlags;
use rio_vt::crosswords::{Crosswords, CrosswordsSize, Mode};
use rio_vt::event::{TerminalDamage, VoidListener, WindowId};
use rio_vt::performer::handler::Processor;
use standalone_vt_common::canonical::{
    ATTR_BOLD, ATTR_DIM, ATTR_HIDDEN, ATTR_INVERSE, ATTR_ITALIC, ATTR_STRIKEOUT, ATTR_UNDERLINE,
    ATTR_WIDE, ATTR_WIDE_SPACER, CanonicalCell, CanonicalColor, CanonicalCursor, ViewportMirror,
    hash_combining_chars,
};
use standalone_vt_common::runner::{VtEngine, run_cli};

struct RioEngine {
    term: Crosswords<VoidListener>,
    processor: Processor,
}

#[inline]
fn map_color(c: AnsiColor) -> CanonicalColor {
    match c {
        AnsiColor::Indexed(idx) => CanonicalColor::Indexed(idx),
        AnsiColor::Spec(rgb) => CanonicalColor::Rgb(rgb.r, rgb.g, rgb.b),
        AnsiColor::Named(named) => match named {
            NamedColor::Black => CanonicalColor::Indexed(0),
            NamedColor::Red => CanonicalColor::Indexed(1),
            NamedColor::Green => CanonicalColor::Indexed(2),
            NamedColor::Yellow => CanonicalColor::Indexed(3),
            NamedColor::Blue => CanonicalColor::Indexed(4),
            NamedColor::Magenta => CanonicalColor::Indexed(5),
            NamedColor::Cyan => CanonicalColor::Indexed(6),
            NamedColor::White => CanonicalColor::Indexed(7),
            NamedColor::LightBlack => CanonicalColor::Indexed(8),
            NamedColor::LightRed => CanonicalColor::Indexed(9),
            NamedColor::LightGreen => CanonicalColor::Indexed(10),
            NamedColor::LightYellow => CanonicalColor::Indexed(11),
            NamedColor::LightBlue => CanonicalColor::Indexed(12),
            NamedColor::LightMagenta => CanonicalColor::Indexed(13),
            NamedColor::LightCyan => CanonicalColor::Indexed(14),
            NamedColor::LightWhite => CanonicalColor::Indexed(15),
            _ => CanonicalColor::Default,
        },
    }
}

#[inline]
fn map_square(term: &Crosswords<VoidListener>, sq: &Square) -> CanonicalCell {
    let style = term.grid.style_of(sq);
    let f = style.flags;
    let mut attrs = 0u16;
    if f.contains(StyleFlags::BOLD) {
        attrs |= ATTR_BOLD;
    }
    if f.contains(StyleFlags::ITALIC) {
        attrs |= ATTR_ITALIC;
    }
    if f.intersects(StyleFlags::ALL_UNDERLINES) {
        attrs |= ATTR_UNDERLINE;
    }
    if f.contains(StyleFlags::DIM) {
        attrs |= ATTR_DIM;
    }
    if f.contains(StyleFlags::INVERSE) {
        attrs |= ATTR_INVERSE;
    }
    if f.contains(StyleFlags::STRIKEOUT) {
        attrs |= ATTR_STRIKEOUT;
    }
    if f.contains(StyleFlags::HIDDEN) {
        attrs |= ATTR_HIDDEN;
    }
    if sq.is_wide() {
        attrs |= ATTR_WIDE;
    }
    if sq.is_spacer() || sq.is_leading_spacer() {
        attrs |= ATTR_WIDE_SPACER;
    }
    let combining_hash = sq
        .extras_id_checked()
        .and_then(|id| term.grid.extras_table.get(id))
        .map_or(0, |ex| hash_combining_chars(&ex.zerowidth));
    let ch = if sq.is_bg_only() { ' ' } else { sq.c() };
    CanonicalCell::new(
        ch,
        combining_hash,
        attrs,
        map_color(style.fg),
        map_color(style.bg),
    )
}

impl VtEngine for RioEngine {
    const NAME: &'static str = "rio-vt";
    const VERSION: &'static str = "0.5.32";
    const SUPPORTS_MODE_2027: bool = true;
    const SUPPORTS_IDLE_COMPRESS: bool = false;

    fn new(rows: u16, cols: u16, history: usize) -> Self {
        let mut term = Crosswords::new(
            CrosswordsSize::new(usize::from(cols), usize::from(rows)),
            CursorShape::Block,
            VoidListener {},
            WindowId::from(0),
            0,
            history,
        );
        // Match the DEC/xterm/lipan-vt/libghostty-vt default (mode 2027 off until requested).
        term.set_grapheme_clustering(false);
        Self {
            term,
            processor: Processor::default(),
        }
    }

    #[inline]
    fn feed(&mut self, bytes: &[u8]) {
        self.processor.advance(&mut self.term, bytes);
    }

    fn resize(&mut self, rows: u16, cols: u16) {
        self.term
            .resize(CrosswordsSize::new(usize::from(cols), usize::from(rows)));
    }

    fn history_size(&self) -> usize {
        self.term.grid.history_size()
    }

    fn cursor(&self) -> CanonicalCursor {
        let c = self.term.cursor();
        CanonicalCursor {
            row: c.pos.row.0.max(0) as usize,
            col: c.pos.col.0,
            visible: self.term.mode().contains(Mode::SHOW_CURSOR),
        }
    }

    fn extract_text(&self) -> String {
        let hist = self.term.grid.history_size() as i32;
        let rows = self.term.grid.screen_lines() as i32;
        let cols = self.term.grid.columns();
        self.term.bounds_to_string(
            Pos::new(Line(-hist), Column(0)),
            Pos::new(Line(rows - 1), Column(cols.saturating_sub(1))),
        )
    }

    fn read_full_viewport(&mut self, mirror: &mut ViewportMirror) {
        let rows = self.term.grid.screen_lines().min(mirror.rows);
        let cols = self.term.grid.columns().min(mirror.cols);
        for y in 0..rows {
            let dst = mirror.row_mut(y);
            for (x, d) in dst.iter_mut().enumerate().take(cols) {
                let sq = &self.term.grid[Line(y as i32)][Column(x)];
                *d = map_square(&self.term, sq);
            }
        }
        mirror.cursor = self.cursor();
    }

    fn sync_damaged_viewport(&mut self, mirror: &mut ViewportMirror) -> usize {
        let damage = self
            .term
            .peek_damage_event()
            .unwrap_or(TerminalDamage::Noop);
        self.term.reset_damage();
        let rows = self.term.grid.screen_lines().min(mirror.rows);
        let cols = self.term.grid.columns().min(mirror.cols);

        let touched = match damage {
            TerminalDamage::Full => {
                for y in 0..rows {
                    let dst = mirror.row_mut(y);
                    for (x, d) in dst.iter_mut().enumerate().take(cols) {
                        let sq = &self.term.grid[Line(y as i32)][Column(x)];
                        *d = map_square(&self.term, sq);
                    }
                    self.term.grid[Line(y as i32)].dirty = false;
                }
                rows
            }
            TerminalDamage::Noop | TerminalDamage::CursorOnly => {
                let mut count = 0usize;
                for y in 0..rows {
                    if self.term.grid[Line(y as i32)].dirty {
                        let dst = mirror.row_mut(y);
                        for (x, d) in dst.iter_mut().enumerate().take(cols) {
                            let sq = &self.term.grid[Line(y as i32)][Column(x)];
                            *d = map_square(&self.term, sq);
                        }
                        self.term.grid[Line(y as i32)].dirty = false;
                        count += 1;
                    }
                }
                count
            }
            TerminalDamage::Partial => {
                let mut count = 0usize;
                for y in 0..rows {
                    if self.term.grid[Line(y as i32)].dirty {
                        let dst = mirror.row_mut(y);
                        for (x, d) in dst.iter_mut().enumerate().take(cols) {
                            let sq = &self.term.grid[Line(y as i32)][Column(x)];
                            *d = map_square(&self.term, sq);
                        }
                        self.term.grid[Line(y as i32)].dirty = false;
                        count += 1;
                    }
                }
                count
            }
        };
        mirror.cursor = self.cursor();
        touched
    }

    fn reset_damage(&mut self) {
        self.term.reset_damage();
        let rows = self.term.grid.screen_lines();
        for y in 0..rows {
            self.term.grid[Line(y as i32)].dirty = false;
        }
    }
}

fn main() {
    run_cli::<RioEngine>();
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
        let mut eng = RioEngine::new(DEFAULT_ROWS, DEFAULT_COLS, 200);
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
        let mut eng = RioEngine::new(DEFAULT_ROWS, DEFAULT_COLS, 200);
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
    fn corpus_recordings_and_resize_roundtrip_match_expected() {
        let corpus = default_corpus_dir();
        for rec in APP_RECORDINGS {
            let bytes = load_corpus_file(&corpus, rec.filename);
            let mut eng = RioEngine::new(rec.rows, rec.cols, rec.history);
            eng.feed(&bytes);
            assert!(
                check_app_expected(rec.id, &eng.extract_text()).is_ok(),
                "corpus check failed for {}",
                rec.id
            );
        }
        for id in [
            "resize-ascii-10k",
            "resize-styled-10k",
            "resize-cjk-10k",
            "resize-emoji-10k",
        ] {
            let mut spec = find_resize_spec(id);
            spec.line_count = 120;
            let (bytes, expected) = build_resize_workload(spec);
            let mut eng = RioEngine::new(spec.rows, spec.start_cols, spec.history_limit);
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
