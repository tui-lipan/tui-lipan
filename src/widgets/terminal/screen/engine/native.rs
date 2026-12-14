//! An opt-in Rust grid and VT handler. The byte parser is the same vte
//! state machine already used for semantic events. Both consumers see each
//! dispatch before the next character, so cursor anchors need no scan ahead.
use super::*;
use std::borrow::Cow;
use std::rc::Rc;

#[derive(Clone, Debug, Eq, PartialEq)]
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

#[derive(Clone, Debug, Eq, PartialEq)]
pub(in super::super) struct Cell {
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
    fn uri(&self) -> &str {
        self
    }
}

impl Cell {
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
    fn ch(&self) -> char {
        self.c
    }
    fn attrs(&self) -> CellAttrs {
        CellAttrs::from_bits_truncate(self.flags)
    }
    fn fg(&self) -> CellColor {
        self.style.as_ref().map_or(CellColor::FOREGROUND, |s| s.fg)
    }
    fn bg(&self) -> CellColor {
        self.style.as_ref().map_or(CellColor::BACKGROUND, |s| s.bg)
    }
    fn zerowidth(&self) -> &[char] {
        self.style.as_ref().map_or(&[], |s| &s.combining)
    }
    fn underline_color(&self) -> Option<CellColor> {
        self.style.as_ref().and_then(|s| s.underline)
    }
    fn hyperlink(&self) -> Option<Self::Link> {
        self.style.as_ref().and_then(|s| s.link.clone())
    }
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

pub(in super::super) struct Row<'a> {
    cells: Cow<'a, [Cell]>,
    wrapped: bool,
}

impl RowRead for Row<'_> {
    type Cell = Cell;
    fn cells(&self) -> &[Cell] {
        &self.cells
    }
    fn wrapped(&self) -> bool {
        self.wrapped
    }
}
use crate::widgets::terminal::{ModifyOtherKeys, damage::DamageAccumulator};
use grid::Grid;
use parser::BoundedParser;
use semantic::{ProgramModes, SemanticPerform};
use vte::{Params, Perform};

mod control;
mod dcs;
mod edit;
mod grid;
mod parser;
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
    damage: DamageAccumulator,
    step: GridStep,
    shape: Option<EngineCursorShape>,
    blink: Option<bool>,
    cursor_color: Option<(u8, u8, u8)>,
    palette: TerminalColorPalette,
    geometry: (u16, u16, TerminalCellSize),
    clipboard: Vec<TerminalClipboardEvent>,
    title: Option<String>,
    titles: Vec<Option<String>>,
    bells: u64,
    styles: Vec<Rc<Style>>,
    accents: Accents,
    clusters: edit::cluster::Cache,
    sync: bool,
    default_grapheme_clustering: bool,
    grapheme_clustering: bool,
    alternate_scroll: bool,
    save_cursor_mode: bool,
    alt_saved_primary: bool,
    saved_modes: control::SavedModes,
    dcs: dcs::DcsState,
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
            damage: DamageAccumulator::default(),
            step: GridStep::default(),
            shape: None,
            blink: None,
            cursor_color: None,
            palette: TerminalColorPalette::default(),
            geometry: (config.rows, config.cols, TerminalCellSize::default()),
            clipboard: Vec::new(),
            title: None,
            titles: Vec::new(),
            bells: 0,
            styles: Vec::new(),
            accents: Default::default(),
            clusters: Default::default(),
            sync: false,
            default_grapheme_clustering,
            grapheme_clustering: default_grapheme_clustering,
            alternate_scroll: true,
            save_cursor_mode: false,
            alt_saved_primary: false,
            saved_modes: control::SavedModes::default(),
            dcs: dcs::DcsState::default(),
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
        let step = std::mem::take(&mut self.state.step);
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

pub(in super::super) struct NativeEngine {
    parser: BoundedParser,
    state: State,
    held: Vec<u8>,
    painted_cursor: Option<GridPoint>,
}

impl NativeEngine {
    pub(in super::super) fn write_history_snapshot<W: std::io::Write>(
        &mut self,
        writer: &mut W,
    ) -> std::io::Result<()> {
        self.with_primary_screen(|engine| engine.state.screen.grid.write_history_snapshot(writer))
    }

    pub(in super::super) fn prepend_history_snapshot(
        &mut self,
        bytes: &[u8],
    ) -> std::io::Result<usize> {
        let alt = self.state.alt();
        if alt {
            self.state.swap();
        }
        let result = self.state.screen.grid.prepend_history_snapshot(bytes);
        if alt {
            self.state.swap();
        }
        if result.is_ok() {
            self.state.damage.mark_full();
        }
        result
    }

    pub(in super::super) fn export_viewport_diff(
        &mut self,
        full: bool,
        damage: TerminalDamage,
    ) -> Vec<u8> {
        let rows = self.state.screen.grid.rows;
        let cols = self.state.screen.grid.cols;
        let dirty_rows: Vec<u16> = match if full { TerminalDamage::Full } else { damage } {
            TerminalDamage::Full => (0..rows as u16).collect(),
            TerminalDamage::Rows(list) => list.into_iter().map(|d| d.row).collect(),
            TerminalDamage::None => Vec::new(),
        };
        let alt = self.state.alt();
        let has_title = self.state.title.is_some();
        let has_cursor_color = self.state.cursor_color.is_some();
        let flags = u8::from(full)
            | (u8::from(alt) << 1)
            | (u8::from(self.state.grapheme_clustering) << 2)
            | (u8::from(has_title) << 3)
            | (u8::from(has_cursor_color) << 4);
        let shape_byte = match self.state.shape {
            None => 0,
            Some(EngineCursorShape::Block) => 1,
            Some(EngineCursorShape::Underline) => 2,
            Some(EngineCursorShape::Beam) => 3,
            Some(EngineCursorShape::HollowBlock) => 4,
            Some(EngineCursorShape::Hidden) => 5,
        };
        let blink_byte = match self.state.blink {
            None => 0,
            Some(false) => 1,
            Some(true) => 2,
        };

        let mut out = Vec::with_capacity(64 + dirty_rows.len() * 96);
        out.extend_from_slice(b"TLVD");
        out.push(1); // version
        out.push(flags);
        out.extend_from_slice(&(rows as u16).to_le_bytes());
        out.extend_from_slice(&(cols as u16).to_le_bytes());
        out.extend_from_slice(&(self.state.screen.grid.x as u16).to_le_bytes());
        out.extend_from_slice(&(self.state.screen.grid.y as u16).to_le_bytes());
        out.push(shape_byte);
        out.push(blink_byte);
        out.extend_from_slice(&self.state.flags.0.to_le_bytes());
        out.extend_from_slice(&self.state.screen.keys.to_le_bytes());
        out.extend_from_slice(&(self.state.screen.grid.history_size() as u32).to_le_bytes());
        if let Some(title) = &self.state.title {
            let tb = title.as_bytes();
            let tlen = tb.len().min(u16::MAX as usize);
            out.extend_from_slice(&(tlen as u16).to_le_bytes());
            out.extend_from_slice(&tb[..tlen]);
        }
        if let Some((r, g, b)) = self.state.cursor_color {
            out.extend_from_slice(&[r, g, b]);
        }
        self.state.screen.grid.encode_live_rows(&dirty_rows, &mut out);
        out
    }

    pub(in super::super) fn apply_viewport_diff(
        &mut self,
        bytes: &[u8],
    ) -> std::io::Result<(TerminalDamage, bool, bool, bool)> {
        let invalid = |msg: &'static str| std::io::Error::new(std::io::ErrorKind::InvalidData, msg);
        if bytes.len() < 26 || &bytes[..4] != b"TLVD" || bytes[4] != 1 {
            return Err(invalid("invalid viewport diff header"));
        }
        let flags = bytes[5];
        let full = (flags & 1) != 0;
        let alt = (flags & 2) != 0;
        let grapheme_clustering = (flags & 4) != 0;
        let has_title = (flags & 8) != 0;
        let has_cursor_color = (flags & 16) != 0;
        let rows = usize::from(u16::from_le_bytes([bytes[6], bytes[7]]));
        let cols = usize::from(u16::from_le_bytes([bytes[8], bytes[9]]));
        let cx = usize::from(u16::from_le_bytes([bytes[10], bytes[11]]));
        let cy = usize::from(u16::from_le_bytes([bytes[12], bytes[13]]));
        let shape = match bytes[14] {
            0 => None,
            1 => Some(EngineCursorShape::Block),
            2 => Some(EngineCursorShape::Underline),
            3 => Some(EngineCursorShape::Beam),
            4 => Some(EngineCursorShape::HollowBlock),
            5 => Some(EngineCursorShape::Hidden),
            _ => return Err(invalid("unknown cursor shape")),
        };
        let blink = match bytes[15] {
            0 => None,
            1 => Some(false),
            2 => Some(true),
            _ => return Err(invalid("unknown cursor blink")),
        };
        let mode_flags = ModeFlags(u32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]));
        let keys = u16::from_le_bytes([bytes[20], bytes[21]]);
        let _remote_history = u32::from_le_bytes([bytes[22], bytes[23], bytes[24], bytes[25]]);
        let mut pos = 26;
        let title = if has_title {
            if pos + 2 > bytes.len() {
                return Err(invalid("truncated viewport diff title len"));
            }
            let tlen = usize::from(u16::from_le_bytes([bytes[pos], bytes[pos + 1]]));
            pos += 2;
            if pos + tlen > bytes.len() {
                return Err(invalid("truncated viewport diff title"));
            }
            let s = std::str::from_utf8(&bytes[pos..pos + tlen])
                .map_err(|_| invalid("invalid utf8 viewport diff title"))?;
            pos += tlen;
            Some(s.to_owned())
        } else {
            None
        };
        let cursor_color = if has_cursor_color {
            if pos + 3 > bytes.len() {
                return Err(invalid("truncated viewport diff cursor color"));
            }
            let c = (bytes[pos], bytes[pos + 1], bytes[pos + 2]);
            pos += 3;
            Some(c)
        } else {
            None
        };

        if rows != self.state.screen.grid.rows || cols != self.state.screen.grid.cols {
            return Err(invalid("viewport diff geometry mismatch"));
        }

        let old_alt = self.state.alt();
        if alt != old_alt {
            self.state.swap();
        }
        let updated_rows = self.state.screen.grid.decode_live_rows(&bytes[pos..])?;
        let old_cursor = (
            self.state.screen.grid.x,
            self.state.screen.grid.y,
            self.state.shape,
            self.state.blink,
            self.state.flags.contains(ModeFlags::SHOW_CURSOR),
        );
        self.state.screen.grid.x = cx.min(cols.saturating_sub(1));
        self.state.screen.grid.y = cy.min(rows.saturating_sub(1));
        self.state.screen.grid.pending_wrap = false;
        self.state.shape = shape;
        self.state.blink = blink;
        self.state.cursor_color = cursor_color;
        let old_modes = self.mode_fingerprint();
        self.state.flags = mode_flags;
        self.state.screen.keys = keys;
        self.state.grapheme_clustering = grapheme_clustering;
        let modes_changed = self.mode_fingerprint() != old_modes;
        let title_changed = self.state.title != title;
        self.state.title = title;
        let new_cursor = (
            self.state.screen.grid.x,
            self.state.screen.grid.y,
            self.state.shape,
            self.state.blink,
            self.state.flags.contains(ModeFlags::SHOW_CURSOR),
        );
        let cursor_changed = new_cursor != old_cursor;

        if full || alt != old_alt {
            self.state.damage.mark_full();
        } else {
            for y in updated_rows {
                self.state
                    .damage
                    .add_row(usize::from(y), 0, cols.saturating_sub(1), rows);
            }
        }
        let damage = self.take_damage();
        Ok((damage, cursor_changed, title_changed, modes_changed))
    }

    pub(in super::super) fn set_default_grapheme_clustering(&mut self, enabled: bool) {
        self.state.default_grapheme_clustering = enabled;
        self.state.grapheme_clustering = enabled;
    }

    #[cfg(test)]
    pub(super) fn limit(&self) -> usize {
        self.state.config.scrollback
    }

    fn drive<O: EngineObserver>(&mut self, mut bytes: &[u8], observer: &mut O) -> GridStep {
        // Keep a partial synchronized frame out of snapshots. Bound the
        // buffer even for a child that never closes the update.
        const END: &[u8] = b"\x1b[?2026l";
        const LIMIT: usize = 2 * 1024 * 1024;
        let mut d = Dispatch {
            state: &mut self.state,
            observer,
            total: GridStep::default(),
            ascii: [0; 128],
            printed_unicode: false,
            stop_at_sync: true,
            len: 0,
        };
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
            d.print_pending();
            d.printed_unicode = false;
        }
        // Even a small PTY read can contain many complete graphemes.
        // Leave single-key echoes on the scalar path. The probe below
        // inspects up to 16 bytes before handing off to the run parser.
        if !d.state.sync && bytes.len() >= 16 {
            let mut ground = self.parser.in_ground();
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
                if bytes.len() >= 512 && !bytes[..64].contains(&0x1b) {
                    bytes = &bytes[d.state.ingest_lines(bytes)..];
                }
                bytes = self.parser.ingest_runs(&mut d, bytes);
            }
        }
        while !bytes.is_empty() {
            if !d.state.sync {
                // vte 0.15 can count a valid byte *after* a partial UTF-8
                // character as consumed if a second scalar is cut short
                // (e.g. "é" split before its continuation, then " 😀").
                // Complete a leading continuation one byte at a time.
                let input = if matches!(bytes[0], 0x80..=0xbf) {
                    &bytes[..1]
                } else {
                    bytes
                };
                let read = self.parser.advance_until_terminated(&mut d, input);
                bytes = &bytes[read..];
                continue;
            }
            let start = self.held.len().saturating_sub(END.len() - 1);
            let take = bytes.len().min(LIMIT - self.held.len());
            self.held.extend_from_slice(&bytes[..take]);
            let found = memchr::memmem::find(&self.held[start..], END);
            if found.is_none() && self.held.len() < LIMIT {
                break;
            }
            let end = found.map_or(self.held.len(), |i| start + i + END.len());
            bytes = &bytes[take - (self.held.len() - end)..];
            d.state.sync = false;
            self.parser.advance(&mut d, &self.held[..end]);
            self.held.clear();
        }
        d.flush();
        d.total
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
            painted_cursor: Some(GridPoint { line: 0, column: 0 }),
        }
    }
    fn reset(&mut self) {
        let geometry = self.state.geometry;
        let default = self.state.default_grapheme_clustering;
        *self = Self::new(self.state.config);
        self.set_default_grapheme_clustering(default);
        self.state.geometry = geometry;
    }
    fn set_default_cursor_style(&mut self, style: EngineCursorStyle) -> bool {
        std::mem::replace(&mut self.state.config.default_cursor_style, style) != style
    }
    fn set_palette(&mut self, palette: &TerminalColorPalette) {
        self.state.palette = *palette;
    }
    fn set_report_geometry(&mut self, rows: u16, cols: u16, cell: TerminalCellSize) {
        self.state.geometry = (rows, cols, cell);
    }
    fn scan_ahead<O: EngineObserver>(&mut self, _: &[u8], _: &mut O) -> Vec<(usize, O::Anchor)> {
        Vec::new()
    }
    fn anchor<O: EngineObserver>(&mut self, anchor: O::Anchor, observer: &mut O) -> GridStep {
        let cursor = (anchor.kind() == AnchorKind::Cursor).then(|| self.state.anchor());
        observer.anchor(anchor, cursor);
        GridStep::default()
    }
    fn feed<O: EngineObserver>(&mut self, bytes: &[u8], observer: &mut O) -> GridStep {
        self.drive(bytes, observer)
    }
    fn sync_pending(&self) -> bool {
        self.state.sync
    }
    fn commit_sync<O: EngineObserver>(&mut self, observer: &mut O) -> GridStep {
        self.state.sync = false;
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
        d.state.sync = false;
        d.flush();
        d.total
    }
    fn resume_sync<O: EngineObserver>(&mut self, _: &mut O) -> GridStep {
        self.state.sync = true;
        GridStep::default()
    }
    fn take_damage(&mut self) -> TerminalDamage {
        let current = self
            .state
            .flags
            .contains(ModeFlags::SHOW_CURSOR)
            .then(|| self.display_cursor());
        if self.painted_cursor != current {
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
        let (primary, alt) = if s.alt() {
            (&mut s.other, &mut s.screen)
        } else {
            (&mut s.screen, &mut s.other)
        };
        let out = primary.grid.resize(&request, false);
        alt.grid.resize(&request, true);
        let width = usize::from(request.cols);
        s.tabs.truncate(width);
        s.tabs.extend((s.tabs.len()..width).map(|i| i % 8 == 0));
        s.config.rows = request.rows;
        s.config.cols = request.cols;
        s.top = 0;
        s.bottom = request.rows.into();
        s.damage.mark_full();
        out
    }
    fn screen_lines(&self) -> usize {
        self.state.screen.grid.rows
    }
    fn columns(&self) -> usize {
        self.state.screen.grid.cols
    }
    fn history_size(&self) -> usize {
        self.state.screen.grid.history_size()
    }
    fn display_offset(&self) -> usize {
        self.state.screen.grid.offset
    }
    fn scroll_display_to(&mut self, offset: usize) {
        self.state.screen.grid.offset = offset.min(self.history_size());
    }
    fn modes(&self) -> ModeFlags {
        self.state.modes()
    }
    fn replay_needs_alt_clear(&self) -> bool {
        self.state.alt() && self.state.other.pen.bg() != CellColor::BACKGROUND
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
    fn cursor(&self) -> GridPoint {
        let g = &self.state.screen.grid;
        GridPoint {
            line: g.y as i32,
            column: g.x,
        }
    }
    fn display_cursor(&self) -> GridPoint {
        let g = &self.state.screen.grid;
        let mut p = self.cursor();
        if g.line(g.y)[g.x]
            .attrs()
            .contains(CellAttrs::WIDE_CHAR_SPACER)
        {
            p.column = p.column.saturating_sub(1);
        }
        p
    }
    fn cursor_style(&self) -> EngineCursorStyle {
        self.state.effective_cursor_style()
    }
    fn cursor_color(&self) -> Option<(u8, u8, u8)> {
        self.state.cursor_color
    }
    fn cursor_template(&self) -> CursorTemplate<Self::Link> {
        self.state.screen.pen.cursor_pen()
    }

    fn replay_state(&self) -> Option<ReplayState<Self::Link>> {
        let s = &self.state;
        let saved = &s.screen.saved;
        Some(ReplayState {
            saved: (saved.cols != 0).then(|| ReplayPosition {
                point: GridPoint {
                    line: saved.y as i32,
                    column: saved.x,
                },
                pen: saved.pen.cursor_pen(),
                pending_wrap: saved.pending_wrap(s.screen.grid.cols),
            }),
            pending_wrap: s.screen.grid.pending_wrap,
            insert: s.insert,
            newline: s.newline,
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
    fn push_line_text<'a>(&'a self, i: usize, out: &mut String, cache: &mut TextCache<'a>) {
        if !self.state.screen.grid.push_saved_text(i, out, false, cache) {
            super::super::push_plain_line_text(&self.row(i), out);
        }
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
