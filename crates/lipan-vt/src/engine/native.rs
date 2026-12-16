//! Rust grid and VT handler. The byte parser is the same vte
//! state machine already used for semantic events. Both consumers see each
//! dispatch before the next character, so cursor anchors need no scan ahead.
use super::*;
use std::borrow::Cow;
use std::rc::Rc;

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
struct Style {
    fg: CellColor,
    bg: CellColor,
    underline: Option<CellColor>,
    link: Option<Rc<str>>,
    // Keep common emoji sequences in the shared style. Long clusters
    // spill to the heap and still obey the per-cell retention limit.
    combining: smallvec::SmallVec<[char; 4]>,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            fg: CellColor::FOREGROUND,
            bg: CellColor::BACKGROUND,
            underline: None,
            link: None,
            combining: smallvec::SmallVec::new(),
        }
    }
}

/// One terminal column with its glyph, attributes and colors.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Cell {
    c: char,
    flags: u16,
    style: Option<Rc<Style>>,
}

impl Default for Cell {
    fn default() -> Self {
        Self {
            c: ' ',
            flags: 0,
            style: None,
        }
    }
}

impl LinkRead for Rc<str> {
    #[inline]
    fn uri(&self) -> &str {
        self
    }
}

impl Cell {
    /// OSC 8 hyperlink target, if present.
    #[inline]
    pub fn link(&self) -> Option<&str> {
        self.style.as_ref()?.link.as_deref()
    }

    fn cursor_pen(&self) -> CursorTemplate<Rc<str>> {
        CursorTemplate {
            fg: self.fg(),
            bg: self.bg(),
            attrs: self.attrs(),
            underline_color: self.underline_color(),
            hyperlink: self.hyperlink(),
        }
    }
}

impl CellRead for Cell {
    type Link = Rc<str>;
    #[inline]
    fn ch(&self) -> char {
        self.c
    }
    #[inline]
    fn attrs(&self) -> CellAttrs {
        CellAttrs::from_bits_truncate(self.flags)
    }
    #[inline]
    fn fg(&self) -> CellColor {
        self.style.as_ref().map_or(CellColor::FOREGROUND, |s| s.fg)
    }
    #[inline]
    fn bg(&self) -> CellColor {
        self.style.as_ref().map_or(CellColor::BACKGROUND, |s| s.bg)
    }
    #[inline]
    fn zerowidth(&self) -> &[char] {
        self.style.as_ref().map_or(&[], |s| &s.combining)
    }
    #[inline]
    fn underline_color(&self) -> Option<CellColor> {
        self.style.as_ref().and_then(|s| s.underline)
    }
    #[inline]
    fn hyperlink(&self) -> Option<Self::Link> {
        self.style.as_ref().and_then(|s| s.link.clone())
    }
    #[inline]
    fn continues_run(&self, first: &Self) -> bool {
        self.flags == first.flags
            && match (&self.style, &first.style) {
                (None, None) => true,
                (Some(a), Some(b)) => {
                    Rc::ptr_eq(a, b) && a.combining.is_empty() && a.link.is_none()
                }
                _ => false,
            }
    }
    #[inline]
    fn is_empty(&self) -> bool {
        matches!(self.c, ' ' | '\t')
            && self.bg() == CellColor::BACKGROUND
            && self.fg() == CellColor::FOREGROUND
            && !self.attrs().intersects(
                CellAttrs::INVERSE
                    | CellAttrs::ALL_UNDERLINES
                    | CellAttrs::STRIKEOUT
                    | CellAttrs::SPACERS,
            )
            && self.zerowidth().is_empty()
    }
}

/// A physical terminal row, borrowed or decoded from compact history.
pub struct Row<'a> {
    cells: Cow<'a, [Cell]>,
    wrapped: bool,
}

impl RowRead for Row<'_> {
    type Cell = Cell;
    #[inline]
    fn cells(&self) -> &[Cell] {
        &self.cells
    }
    #[inline]
    fn wrapped(&self) -> bool {
        self.wrapped
    }
}
use crate::ModifyOtherKeys;
use grid::Grid;
pub use grid::snapshot::DecodedHistorySnapshot;
use parser::BoundedParser;
use semantic::{ProgramModes, SemanticPerform};
use vte::{Params, Perform};

mod control;
mod dcs;
mod edit;
mod grid;
mod parser;
mod pens;
mod resume;
mod style;

#[derive(Clone, Default)]
struct SavedCursor {
    x: usize,
    y: usize,
    cols: usize,
    wrapped: bool,
    pen: Cell,
    charsets: [bool; 4],
    charset: usize,
}

impl SavedCursor {
    fn pending_wrap(&self, cols: usize) -> bool {
        // A backtab can leave the pending advance away from the margin.
        self.wrapped && (self.cols == cols || self.x + 1 >= cols)
    }

    /// Clamp to a resized grid as xterm and Alacritty do. Keeping
    /// coordinates outside the grid would make DECRC depend on resize history.
    fn fit(&mut self, rows: usize, cols: usize) {
        if self.cols == 0 {
            return;
        }
        self.wrapped = self.pending_wrap(cols);
        self.x = self.x.min(cols - 1);
        self.y = self.y.min(rows - 1);
        self.cols = cols;
    }
}

struct Screen {
    grid: Grid,
    pen: Cell,
    saved: SavedCursor,
    keyboard: Vec<u16>,
    keys: u16,
    charsets: [bool; 4],
    charset: usize,
}

impl Screen {
    fn new(config: EngineConfig, limit: usize) -> Self {
        Self {
            grid: Grid::new(config.rows.into(), config.cols.into(), limit),
            pen: Cell::default(),
            saved: SavedCursor::default(),
            keyboard: Vec::new(),
            keys: 0,
            charsets: [false; 4],
            charset: 0,
        }
    }

    fn save(&mut self) {
        self.saved = SavedCursor {
            x: self.grid.x,
            y: self.grid.y,
            cols: self.grid.cols,
            wrapped: self.grid.pending_wrap,
            pen: self.pen.clone(),
            charset: self.charset,
            charsets: self.charsets,
        };
    }
}

// Each of these scalars breaks on both sides within this set. Keep
// combining Cyrillic marks, kana voicing marks and Hangul jamo out.
// Precomposed Hangul syllables cannot join one another (GB6–GB8).
fn independent(c: char) -> bool {
    standalone(c)
        || matches!(c, '\u{370}'..='\u{482}' | '\u{48a}'..='\u{52f}'
            | '\u{2500}'..='\u{257f}' | '\u{3000}'..='\u{3029}'
            | '\u{3041}'..='\u{3096}' | '\u{309b}'..='\u{30ff}'
            | '\u{ac00}'..='\u{d7a3}' | '\u{e000}'..='\u{f8ff}')
}

type Accents = [Option<Rc<Style>>; 8];

struct State {
    config: EngineConfig,
    screen: Screen,
    other: Screen,
    flags: ModeFlags,
    program: ProgramModes,
    top: usize,
    bottom: usize,
    origin: bool,
    insert: bool,
    newline: bool,
    tabs: Vec<bool>,
    last: Option<char>,
    width_recovery: Option<Box<grid::recovery::Recovery>>,
    damage: DamageAccumulator,
    step: GridStep,
    shape: Option<EngineCursorShape>,
    blink: Option<bool>,
    cursor_color: Option<(u8, u8, u8)>,
    palette: Palette,
    geometry: (u16, u16, TerminalCellSize),
    clipboard: Vec<TerminalClipboardEvent>,
    title: Option<String>,
    titles: Vec<Option<String>>,
    bells: u64,
    styles: Vec<Rc<Style>>,
    fg256: Option<Box<[Option<Rc<Style>>; 256]>>,
    sgr_cache: style::SgrCache,
    pens: pens::Pens,
    accents: Accents,
    clusters: edit::cluster::Cache,
    boundaries: edit::cluster::Boundaries,
    sync: bool,
    default_grapheme_clustering: bool,
    grapheme_clustering: bool,
    alternate_scroll: bool,
    save_cursor_mode: bool,
    alt_saved_primary: bool,
    saved_modes: control::SavedModes,
    dcs: dcs::DcsState,
    /// Monotonic counter bumped on primary `CSI 3 J` (`ED3`, even when scrollback is already
    /// empty) and on full resets (`RIS` / `TerminalScreen::reset`).
    history_clear_epoch: u64,
}

impl State {
    fn new(config: EngineConfig, default_grapheme_clustering: bool) -> Self {
        let mut flags = ModeFlags::LINE_WRAP;
        flags.set(ModeFlags::SHOW_CURSOR, true);
        Self {
            config,
            screen: Screen::new(config, config.scrollback),
            other: Screen::new(config, 0),
            flags,
            program: ProgramModes::default(),
            top: 0,
            bottom: config.rows.into(),
            origin: false,
            insert: false,
            newline: false,
            tabs: (0..config.cols).map(|i| i % 8 == 0).collect(),
            last: None,
            width_recovery: None,
            damage: DamageAccumulator::default(),
            step: GridStep::default(),
            shape: None,
            blink: None,
            cursor_color: None,
            palette: Palette::default(),
            geometry: (config.rows, config.cols, TerminalCellSize::default()),
            clipboard: Vec::new(),
            title: None,
            titles: Vec::new(),
            bells: 0,
            styles: Vec::new(),
            fg256: None,
            sgr_cache: None,
            pens: Default::default(),
            accents: Default::default(),
            clusters: Default::default(),
            boundaries: Default::default(),
            sync: false,
            default_grapheme_clustering,
            grapheme_clustering: default_grapheme_clustering,
            alternate_scroll: true,
            save_cursor_mode: false,
            alt_saved_primary: false,
            saved_modes: control::SavedModes::default(),
            dcs: dcs::DcsState::default(),
            history_clear_epoch: 0,
        }
    }

    fn alt(&self) -> bool {
        self.flags.contains(ModeFlags::ALT_SCREEN)
    }

    fn swap(&mut self) {
        let active = self.alt();
        std::mem::swap(&mut self.screen, &mut self.other);
        self.flags.set(ModeFlags::ALT_SCREEN, !active);
    }

    fn anchor(&self) -> CursorAnchor {
        let g = &self.screen.grid;
        CursorAnchor {
            absolute_line: g.history_size() + g.y,
            column: g.x,
            alt_screen: self.alt(),
        }
    }

    #[inline]
    fn modes(&self) -> ModeFlags {
        let mut flags = self.flags;
        flags.set(self.program.flags(), true);
        flags.0 |= u32::from(self.screen.keys & 31) << 12;
        flags
    }

    fn effective_cursor_style(&self) -> EngineCursorStyle {
        let default = self.config.default_cursor_style;
        EngineCursorStyle {
            shape: self.shape.unwrap_or(default.shape),
            blinking: self.blink.unwrap_or(default.blinking),
        }
    }
}

struct Dispatch<'a, O> {
    state: &'a mut State,
    observer: &'a mut O,
    total: GridStep,
    ascii: [u8; 128],
    printed_unicode: bool,
    stop_at_sync: bool,
    len: usize,
}

impl<O: EngineObserver> Dispatch<'_, O> {
    #[inline]
    fn print_pending(&mut self) {
        if self.len != 0 {
            self.state.print_ascii(&self.ascii[..self.len]);
            self.len = 0;
        }
    }

    fn flush(&mut self) {
        self.print_pending();
        let step = self.state.take_step();
        self.observer.grid_step(step);
        self.total.merge(step);
    }

    fn anchor(&mut self) {
        if let Some(anchor) = self.observer.take_anchor() {
            self.flush();
            let cursor = (anchor.kind() == AnchorKind::Cursor).then(|| self.state.anchor());
            self.observer.anchor(anchor, cursor);
        }
    }

    fn semantic(&mut self) -> SemanticPerform<'_, O> {
        SemanticPerform(self.observer, None, &mut self.state.program)
    }
}

pub struct NativeEngine {
    parser: BoundedParser,
    state: State,
    held: Vec<u8>,
    // The held frame began in vte's Ground state.
    held_ground: bool,
    painted_cursor: Option<GridPoint>,
    painted_cursor_style: EngineCursorStyle,
    painted_cursor_color: Option<(u8, u8, u8)>,
}

impl NativeEngine {
    pub fn set_default_grapheme_clustering(&mut self, enabled: bool) {
        self.state.width_recovery = None;
        self.state.default_grapheme_clustering = enabled;
        self.state.grapheme_clustering = enabled;
    }

    pub fn limit(&self) -> usize {
        self.state.config.scrollback
    }

    // With no ESC in the next read, only text and C0 actions can run.
    // A held synchronization, escape prefix or partial character instead
    // needs the complete mutation baseline.
    #[inline]
    pub fn in_ground(&self) -> bool {
        !self.state.sync && self.parser.stash.is_empty() && self.parser.in_ground()
    }

    fn drive<O: EngineObserver>(&mut self, mut bytes: &[u8], observer: &mut O) -> GridStep {
        // Keep a partial synchronized frame out of snapshots. Bound the
        // buffer even for a child that never closes the update.
        const START: &[u8] = b"\x1b[?2026h";
        const LIMIT: usize = 2 * 1024 * 1024;
        // A synchronized update can span many short reads. Even a
        // split terminator must end in 'l' (DECRST) or 'c' (RIS).
        if self.state.sync
            && bytes.len() <= 256
            && self.held.len() + bytes.len() < LIMIT
            && memchr::memchr2(b'l', b'c', bytes).is_none()
        {
            self.held.extend_from_slice(bytes);
            let step = self.state.take_step();
            observer.grid_step(step);
            return step;
        }
        let mut d = Dispatch {
            state: &mut self.state,
            observer,
            total: GridStep::default(),
            ascii: [0; 128],
            printed_unicode: false,
            stop_at_sync: true,
            len: 0,
        };
        if !self.parser.stash.is_empty() {
            bytes = self.parser.join_stash(&mut d, bytes);
            // A completed sequence can open a synchronized update.
            self.held_ground = d.state.sync && self.held.is_empty();
        }
        // A reset or other control prefix can precede a large block of
        // text (e.g. session replay). Let vte handle the first record,
        // then probe for Ground again before batching the following rows.
        if !d.state.sync
            && bytes.len() >= 1024
            && bytes[0] == 0x1b
            && let Some(n) = memchr::memchr(b'\n', bytes)
            && bytes[n + 1..]
                .get(..512)
                .is_some_and(|s| !s.contains(&0x1b))
        {
            let read = self.parser.advance_until_terminated(&mut d, &bytes[..=n]);
            bytes = &bytes[read..];
            // The prefix may have stopped at a synchronized update.
            // Dispatching the mode set leaves vte in Ground.
            self.held_ground = d.state.sync && self.held.is_empty();
            d.print_pending();
            d.printed_unicode = false;
        }
        let mut bail = false;
        'runs: loop {
            // Completing a split escape can leave only a few bytes, perhaps
            // already starting another escape. Only the probe for an unknown
            // parser state needs 16 bytes. In Ground we can take any run.
            let mut ground = self.parser.in_ground();
            if !d.state.sync && !bytes.is_empty() && (ground || bytes.len() >= 16) {
                if !ground && bytes[0].is_ascii() {
                    // A buffered ASCII print after the first byte proves we
                    // have left a control string or a fragmented codepoint.
                    let prefix = 1 + bytes[1..16]
                        .iter()
                        .take_while(|&&b| (32..127).contains(&b))
                        .count();
                    let read = self
                        .parser
                        .advance_until_terminated(&mut d, &bytes[..prefix]);
                    bytes = &bytes[read..];
                    ground = d.len > 0;
                    self.held_ground = d.state.sync && self.held.is_empty();
                    d.print_pending();
                } else if !ground {
                    // A stream of wide scalars can span many reads without
                    // any ASCII. Probe at most one scalar, one byte at a time
                    // to avoid consuming the start of the next character.
                    for _ in 0..4 {
                        if bytes[0].is_ascii() {
                            break;
                        }
                        let n = self.parser.advance_until_terminated(&mut d, &bytes[..1]);
                        bytes = &bytes[n..];
                        if d.printed_unicode {
                            ground = true;
                            break;
                        }
                    }
                }
                if ground {
                    if bytes.len() >= parser::MIN_LINE_BATCH_BYTES && !bytes[..64].contains(&0x1b) {
                        bytes = &bytes[d.state.ingest_lines(bytes)..];
                    }
                    bytes = self.parser.ingest_runs(&mut d, bytes);
                    // A sequence the run parser leaves to vte. Return to
                    // runs once vte has passed it instead of feeding vte
                    // the rest of a large read.
                    bail = !bytes.is_empty();
                    if !d.state.sync && bytes.len() <= parser::STASH && parser::partial(bytes) {
                        self.parser.stash.extend_from_slice(bytes);
                        bytes = &[];
                    }
                    self.held_ground = d.state.sync && self.held.is_empty();
                } else {
                    // The read began inside or right after a sequence vte
                    // owns. Probe again after the next escape.
                    bail = true;
                }
            }
            while !bytes.is_empty() {
                if !d.state.sync {
                    // vte 0.15 can count a valid byte *after* a partial UTF-8
                    // character as consumed if a second scalar is cut short
                    // (e.g. "é" split before its continuation, then " 😀").
                    // Complete a leading continuation one byte at a time.
                    let cut = if matches!(bytes[0], 0x80..=0xbf) {
                        1
                    } else if bail {
                        memchr::memchr(0x1b, &bytes[1..]).map_or(bytes.len(), |i| i + 1)
                    } else {
                        bytes.len()
                    };
                    let read = self.parser.advance_until_terminated(&mut d, &bytes[..cut]);
                    bytes = &bytes[read..];
                    // Stopped by a synchronized update: vte has just dispatched
                    // the mode set and is in Ground.
                    self.held_ground = d.state.sync && self.held.is_empty();
                    if bail && !d.state.sync && read == cut && bytes.len() >= 16 {
                        d.print_pending();
                        d.printed_unicode = false;
                        continue 'runs;
                    }
                    continue;
                }
                // Search before copying. A replay can contain hundreds of
                // short frames in one read. Copying the whole unread suffix
                // on each iteration used to make these reads quadratic.
                let input = &bytes[..bytes.len().min(LIMIT - self.held.len())];
                let end = parser::sync_end(&self.held, input);
                let take = end.unwrap_or(input.len());
                if end.is_none() && self.held.len() + take < LIMIT {
                    self.held.extend_from_slice(input);
                    break;
                }
                let (frame, remaining) = bytes.split_at(take);
                bytes = remaining;
                // Borrow a complete frame directly. Only a fragmented frame
                // needs contiguous storage for the run parser.
                let mut rest = if self.held.is_empty() {
                    frame
                } else {
                    self.held.extend_from_slice(frame);
                    &self.held[..]
                };
                if std::mem::take(&mut self.held_ground) {
                    rest = self.parser.ingest_runs(&mut d, rest);
                }
                // A frame the run parser took whole leaves it in Ground.
                if !rest.is_empty() {
                    self.parser.advance(&mut d, rest);
                }
                self.held.clear();
                // A forced commit at LIMIT also ends the mode, after any
                // queries in the buffered bytes have observed it set.
                d.state.sync = false;
                if !bytes.is_empty() {
                    if self.parser.in_ground() {
                        if let Some(after) = bytes.strip_prefix(START) {
                            d.print_pending();
                            d.state.dcs.cancel_pending();
                            d.anchor();
                            d.state.sync = true;
                            self.held_ground = true;
                            bytes = after;
                        } else {
                            continue 'runs;
                        }
                    } else {
                        bail = true;
                    }
                }
            }
            break;
        }
        d.flush();
        d.total
    }

    fn primary_grid(&self) -> &Grid {
        if self.state.alt() {
            &self.state.other.grid
        } else {
            &self.state.screen.grid
        }
    }

    fn primary_grid_mut(&mut self) -> &mut Grid {
        if self.state.alt() {
            &mut self.state.other.grid
        } else {
            &mut self.state.screen.grid
        }
    }

    pub fn history_clear_epoch(&self) -> u64 {
        self.state.history_clear_epoch
    }

    pub fn write_history_snapshot<W: std::io::Write>(
        &self,
        writer: &mut W,
    ) -> std::io::Result<bool> {
        if self.replay_requires_history() {
            return Ok(false);
        }
        let grid = self.primary_grid();
        let source = PrimaryHistoryView {
            grid,
            tabs: &self.state.tabs,
        };
        grid.write_history_snapshot_with_vt(
            |out| super::super::replay::write_history_repaint(&source, out),
            writer,
        )
    }

    fn into_primary_grid(self) -> Grid {
        if self.state.alt() {
            self.state.other.grid
        } else {
            self.state.screen.grid
        }
    }

    pub fn prepend_history_snapshot_step(
        &mut self,
        snapshot: &mut DecodedHistorySnapshot,
        max_work: Option<usize>,
    ) -> std::io::Result<usize> {
        self.primary_grid_mut()
            .prepend_history_snapshot_step(snapshot, max_work)
    }
}

struct PrimaryHistoryView<'a> {
    grid: &'a Grid,
    tabs: &'a [bool],
}

impl super::super::replay::HistoryReplaySource for PrimaryHistoryView<'_> {
    type Cell = Cell;
    type Row<'a>
        = Row<'a>
    where
        Self: 'a;

    #[inline]
    fn history_size(&self) -> usize {
        self.grid.history_size()
    }

    fn row(&self, i: usize) -> Self::Row<'_> {
        Row {
            cells: self.grid.row(i),
            wrapped: self.grid.wrapped(i),
        }
    }

    fn replay_patch(&self, i: usize) -> Option<ReplayPatch<'_>> {
        self.grid.replay_patch(i)
    }

    fn plain_replay_row<'a>(
        &'a self,
        i: usize,
        out: &mut String,
        cache: &mut TextCache<'a>,
        clustered: &mut Option<bool>,
    ) -> bool {
        if let Some(ok) = self.grid.packed_replay(i, out, clustered) {
            return ok;
        }
        self.grid.push_saved_text(i, out, true, cache)
            && (*clustered != Some(true) || out.is_ascii())
            && memchr::memchr2(b'\t', 0x7f, out.as_bytes()).is_none()
    }

    fn tabs(&self) -> &[bool] {
        self.tabs
    }
}

impl TerminalEngine for NativeEngine {
    type Link = Rc<str>;
    type Row<'a> = Row<'a>;
    fn new(config: EngineConfig) -> Self {
        Self {
            parser: BoundedParser::default(),
            state: State::new(config, false),
            held: Vec::new(),
            held_ground: false,
            painted_cursor: Some(GridPoint { line: 0, column: 0 }),
            painted_cursor_color: None,
            painted_cursor_style: config.default_cursor_style,
        }
    }
    fn reset(&mut self) {
        let geometry = self.state.geometry;
        let default = self.state.default_grapheme_clustering;
        let history_clear_epoch = self.state.history_clear_epoch.wrapping_add(1);
        *self = Self::new(self.state.config);
        self.set_default_grapheme_clustering(default);
        self.state.geometry = geometry;
        self.state.damage.mark_full();
        self.state.history_clear_epoch = history_clear_epoch;
    }
    fn set_default_cursor_style(&mut self, style: EngineCursorStyle) -> bool {
        std::mem::replace(&mut self.state.config.default_cursor_style, style) != style
    }
    fn set_palette(&mut self, palette: &Palette) {
        self.state.palette = *palette;
    }
    fn set_report_geometry(&mut self, rows: u16, cols: u16, cell: TerminalCellSize) {
        self.state.geometry = (rows, cols, cell);
    }
    fn scan_ahead<O: EngineObserver>(
        &mut self,
        _: &[u8],
        _: &mut O,
    ) -> Vec<(usize, super::EngineStop<O::Anchor>)> {
        Vec::new()
    }
    fn anchor<O: EngineObserver>(&mut self, anchor: O::Anchor, observer: &mut O) -> GridStep {
        let cursor = (anchor.kind() == AnchorKind::Cursor).then(|| self.state.anchor());
        observer.anchor(anchor, cursor);
        GridStep::default()
    }
    #[inline]
    fn feed<O: EngineObserver>(&mut self, mut bytes: &[u8], observer: &mut O) -> GridStep {
        // A short text read needs no escape dispatcher or ASCII staging
        // buffer. Report its grid step exactly as Dispatch::flush would.
        if self.in_ground()
            && let Some(runs) = parser::short_ascii(bytes, &mut [0; 16])
        {
            let s = &mut self.state;
            debug_assert!(!s.dcs.has_pending());
            for &len in runs {
                let (head, tail) = bytes.split_at(usize::from(len));
                if !head.is_empty() {
                    s.print_ascii(head);
                }
                bytes = match tail {
                    [b'\r', b'\n', rest @ ..] => {
                        s.carriage_return();
                        s.index(true);
                        rest
                    }
                    [b'\r', rest @ ..] => {
                        s.carriage_return();
                        rest
                    }
                    _ => {
                        s.line_feed();
                        &tail[1..]
                    }
                };
            }
            if !bytes.is_empty() {
                s.print_ascii(bytes);
            }
        } else {
            // Alternating UTF-8 glyphs and escapes would hand the same run
            // from the short parser to the dispatcher. On larger fragments
            // a word-sized ASCII check is cheaper than starting twice.
            if bytes.len() <= parser::STASH
                && !self.state.sync
                && self.parser.in_ground()
                && (bytes.len() < 16 || bytes.is_ascii() || !bytes.contains(&0x1b))
            {
                bytes = self.parser.short_prefix(&mut self.state, bytes);
            }
            if !bytes.is_empty() {
                return self.drive(bytes, observer);
            }
        }
        let step = self.state.take_step();
        observer.grid_step(step);
        step
    }
    #[inline]
    fn sync_pending(&self) -> bool {
        self.state.sync
    }
    fn commit_sync<O: EngineObserver>(&mut self, observer: &mut O) -> GridStep {
        let mut d = Dispatch {
            state: &mut self.state,
            observer,
            total: GridStep::default(),
            ascii: [0; 128],
            printed_unicode: false,
            stop_at_sync: true,
            len: 0,
        };
        self.parser.advance(&mut d, &self.held);
        self.held.clear();
        self.held_ground = false;
        d.state.sync = false;
        d.flush();
        d.total
    }
    fn resume_sync<O: EngineObserver>(&mut self, observer: &mut O) -> GridStep {
        if !self.parser.stash.is_empty() {
            // Keep byte order: vte sees the cut sequence before held bytes.
            // An incomplete sequence dispatches nothing.
            let stash = std::mem::take(&mut self.parser.stash);
            let mut d = Dispatch {
                state: &mut self.state,
                observer,
                total: GridStep::default(),
                ascii: [0; 128],
                printed_unicode: false,
                stop_at_sync: true,
                len: 0,
            };
            self.parser.advance(&mut d, &stash);
        }
        self.held_ground = false;
        self.state.sync = true;
        GridStep::default()
    }
    fn take_damage(&mut self) -> TerminalDamage {
        let current = self
            .state
            .flags
            .contains(ModeFlags::SHOW_CURSOR)
            .then(|| self.display_cursor());
        let style = self.cursor_style();
        if self.painted_cursor != current
            || self.painted_cursor_color != self.state.cursor_color
            || self.painted_cursor_style != style
        {
            self.painted_cursor_style = style;
            self.painted_cursor_color = self.state.cursor_color;
            let g = &self.state.screen.grid;
            for p in [self.painted_cursor, current].into_iter().flatten() {
                self.state
                    .damage
                    .add_row(p.line as usize + g.offset, p.column, p.column, g.rows);
            }
            self.painted_cursor = current;
        }
        self.state.damage.take()
    }
    fn resize(&mut self, request: ResizeRequest<'_>) -> ResizeOutcome {
        let s = &mut self.state;
        s.width_recovery = None;
        let (primary, alt) = if s.alt() {
            (&mut s.other, &mut s.screen)
        } else {
            (&mut s.screen, &mut s.other)
        };
        let mut out = primary.grid.resize(&request, false);
        // A resize commits a provisional scroll without another feed.
        out.evicted += std::mem::take(&mut s.step.evicted);
        alt.grid.resize(&request, true);
        let (rows, cols) = (usize::from(request.rows), usize::from(request.cols));
        if s.alt_saved_primary {
            // DECSET 1049 saved the hidden primary cursor, which only a
            // resize can move. Keep the saved cursor on the reflowed text.
            primary.save();
        } else {
            primary.saved.fit(rows, cols);
        }
        alt.saved.fit(rows, cols);
        s.tabs.truncate(cols);
        s.tabs.extend((s.tabs.len()..cols).map(|i| i % 8 == 0));
        s.config.rows = request.rows;
        s.config.cols = request.cols;
        s.top = 0;
        s.bottom = request.rows.into();
        s.damage.mark_full();
        out
    }
    #[inline]
    fn screen_lines(&self) -> usize {
        self.state.screen.grid.rows
    }
    #[inline]
    fn columns(&self) -> usize {
        self.state.screen.grid.cols
    }
    #[inline]
    fn history_size(&self) -> usize {
        self.state.screen.grid.history_size()
    }
    #[inline]
    fn display_offset(&self) -> usize {
        self.state.screen.grid.offset
    }
    fn scroll_display_to(&mut self, offset: usize) {
        self.state.screen.grid.offset = offset.min(self.history_size());
    }
    #[inline]
    fn modes(&self) -> ModeFlags {
        self.state.modes()
    }
    fn replay_grapheme_modes(&self) -> Option<(bool, bool)> {
        Some((
            self.state.default_grapheme_clustering,
            self.state.grapheme_clustering,
        ))
    }
    fn modify_other_keys(&self) -> ModifyOtherKeys {
        self.state.program.modify_other_keys()
    }
    #[inline]
    fn mode_fingerprint(&self) -> u64 {
        let s = &self.state;
        u64::from(s.modes().0)
            | (s.program.fingerprint() << 32)
            | (u64::from(s.grapheme_clustering) << 59)
            | (u64::from(s.insert) << 60)
            | (u64::from(s.newline) << 61)
            | (u64::from(s.origin) << 62)
            | (u64::from(s.alternate_scroll) << 63)
    }
    #[inline]
    fn cursor(&self) -> GridPoint {
        let g = &self.state.screen.grid;
        GridPoint {
            line: g.y as i32,
            column: g.x,
        }
    }
    #[inline]
    fn display_cursor(&self) -> GridPoint {
        let g = &self.state.screen.grid;
        let mut p = self.cursor();
        if g.cursor_on_spacer() {
            p.column = p.column.saturating_sub(1);
        }
        p
    }
    #[inline]
    fn cursor_style(&self) -> EngineCursorStyle {
        self.state.effective_cursor_style()
    }
    fn cursor_color(&self) -> Option<(u8, u8, u8)> {
        self.state.cursor_color
    }
    fn cursor_template(&self) -> CursorTemplate<Self::Link> {
        self.state.screen.pen.cursor_pen()
    }

    fn write_keyboard_stack(&self, writer: &mut impl std::io::Write) -> std::io::Result<bool> {
        self.write_key_stack(writer)?;
        Ok(true)
    }

    fn alt_keeps_saved(&self) -> bool {
        self.state.alt() && !self.state.alt_saved_primary
    }

    fn insert_mode(&self) -> bool {
        self.state.insert
    }

    fn newline_mode(&self) -> bool {
        self.state.newline
    }

    fn pending_wrap(&self) -> bool {
        self.state.screen.grid.pending_wrap
    }

    fn charsets(&self) -> Charsets {
        let screen = &self.state.screen;
        Charsets {
            graphics: screen.charsets,
            active: screen.charset as u8,
        }
    }

    fn saved_cursor(&self) -> Option<ReplayPosition<Self::Link>> {
        let saved = &self.state.screen.saved;
        (saved.cols != 0).then(|| ReplayPosition {
            point: GridPoint {
                line: saved.y as i32,
                column: saved.x,
            },
            pen: saved.pen.cursor_pen(),
            pending_wrap: saved.pending_wrap(self.state.screen.grid.cols),
            charsets: Charsets {
                graphics: saved.charsets,
                active: saved.charset as u8,
            },
        })
    }

    fn replay_state(&self) -> Option<ReplayState> {
        let s = &self.state;
        Some(ReplayState {
            origin: s.origin,
            margins: s.top..s.bottom,
            tabs: s.tabs.clone(),
        })
    }

    fn title(&self) -> Option<String> {
        self.state.title.clone()
    }
    fn bell_count(&self) -> u64 {
        self.state.bells
    }
    #[inline]
    fn clipboard_event_count(&self) -> usize {
        self.state.clipboard.len()
    }
    fn drain_clipboard_events(&mut self) -> Vec<TerminalClipboardEvent> {
        std::mem::take(&mut self.state.clipboard)
    }
    fn row(&self, i: usize) -> Self::Row<'_> {
        let grid = &self.state.screen.grid;
        Row {
            cells: grid.row(i),
            wrapped: grid.wrapped(i),
        }
    }
    fn visit_snapshot_runs<'a>(
        &'a self,
        absolute: usize,
        cols: u16,
        scratch: &mut String,
        cache: &mut TextCache<'a>,
        visit: impl FnMut(&str, CellColor, CellColor, CellAttrs),
    ) -> Option<bool> {
        self.state
            .screen
            .grid
            .visit_snapshot_runs(absolute, cols, scratch, cache, visit)
    }
    fn push_line_text<'a>(&'a self, i: usize, out: &mut String, cache: &mut TextCache<'a>) {
        if !self.state.screen.grid.push_saved_text(i, out, false, cache) {
            push_plain_line_text(&self.row(i), out);
        }
    }
    fn visit_packed_row(&self, absolute: usize, visit: impl FnMut(&str, usize)) -> bool {
        self.state.screen.grid.visit_packed_row(absolute, visit)
    }
    fn push_scalar_row<'a>(
        &'a self,
        i: usize,
        out: &mut String,
        cache: &mut TextCache<'a>,
    ) -> Option<(&'a str, bool)> {
        self.state.screen.grid.push_scalar_row(i, out, cache)
    }
    fn replay_patch(&self, i: usize) -> Option<ReplayPatch<'_>> {
        self.state.screen.grid.replay_patch(i)
    }
    fn plain_replay_row<'a>(
        &'a self,
        i: usize,
        out: &mut String,
        cache: &mut TextCache<'a>,
        clustered: &mut Option<bool>,
    ) -> bool {
        if let Some(ok) = self.state.screen.grid.packed_replay(i, out, clustered) {
            return ok;
        }
        self.state.screen.grid.push_saved_text(i, out, true, cache)
            && (*clustered != Some(true) || out.is_ascii())
            // HT carries positioning semantics and vte can print DEL.
            && memchr::memchr2(b'\t', 0x7f, out.as_bytes()).is_none()
    }
    fn row_wrapped(&self, i: usize) -> bool {
        self.state.screen.grid.wrapped(i)
    }
    fn with_replay_screen<R>(&mut self, primary: bool, read: impl FnOnce(&Self) -> R) -> R {
        if primary && self.state.alt() {
            self.with_primary_screen(read)
        } else {
            self.before_provisional_glyph(read)
        }
    }
    fn with_primary_screen<R>(&mut self, read: impl FnOnce(&Self) -> R) -> R {
        let alt = self.state.alt();
        if alt {
            self.state.swap();
        }
        let result = read(self);
        if alt {
            self.state.swap();
        }
        result
    }
}
