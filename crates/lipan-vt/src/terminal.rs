use crate::engine::{
    AnchorKind, Cell, CellAttrs, CellColor, CellRead, CursorAnchor, EngineAnchor, EngineConfig,
    EngineCursorShape, EngineCursorStyle, EngineObserver, GridStep, ModeFlags, NativeEngine,
    ResizeRequest, Row, RowRead, TerminalEngine, TextCache,
};
use crate::{TerminalClipboardEvent, TerminalDamage};

/// Zero-based cursor coordinates relative to the live screen.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Cursor {
    /// Row from the top of the live screen.
    pub row: usize,
    /// Column from the left edge.
    pub column: usize,
    /// Whether the application has enabled the cursor.
    pub visible: bool,
}

/// A headless VT parser, primary and alternate grids, and retained history.
///
/// Feed arbitrary chunks of a PTY byte stream in order. The caller owns the
/// PTY, rendering and delivery of replies. Use [`Self::feed_with`] for
/// interactive sessions and [`Self::feed`] for one-way streams.
pub struct Terminal {
    pub(crate) engine: NativeEngine,
}

impl Terminal {
    /// Start a blank screen. Dimensions are at least one cell. A history
    /// limit of zero disables scrollback.
    pub fn new(rows: u16, columns: u16, history_limit: usize) -> Self {
        Self {
            engine: NativeEngine::new(EngineConfig {
                rows: rows.max(1),
                cols: columns.max(1),
                scrollback: history_limit,
                default_cursor_style: EngineCursorStyle {
                    shape: EngineCursorShape::Block,
                    blinking: true,
                },
            }),
        }
    }

    /// Parse output and discard device replies. Incomplete characters and
    /// control sequences are retained for the next call.
    pub fn feed(&mut self, bytes: &[u8]) {
        self.feed_with(bytes, |_| {});
    }

    /// Parse output, delivering terminal replies to the callback in order.
    /// The callback can append each reply to the PTY input queue.
    pub fn feed_with(&mut self, bytes: &[u8], reply: impl FnMut(&[u8])) {
        self.engine.feed(bytes, &mut Replies(reply));
    }

    /// True while the application is holding a synchronized update (DEC 2026).
    pub fn sync_pending(&self) -> bool {
        self.engine.sync_pending()
    }

    /// Finish an outstanding synchronized update after a host timeout.
    pub fn flush_sync(&mut self, reply: impl FnMut(&[u8])) {
        if self.sync_pending() {
            self.engine.commit_sync(&mut Replies(reply));
        }
    }

    /// Set default and active DEC 2027 grapheme clustering. The default is off.
    pub fn set_grapheme_clustering(&mut self, enabled: bool) {
        self.engine.set_default_grapheme_clustering(enabled);
    }

    /// Change dimensions, reflowing the primary screen and its history.
    pub fn resize(&mut self, rows: u16, columns: u16) {
        self.engine.set_report_geometry(
            rows.max(1),
            columns.max(1),
            crate::TerminalCellSize::default(),
        );
        self.engine.resize(ResizeRequest {
            rows: rows.max(1),
            cols: columns.max(1),
            prompt: None,
            track: None,
        });
    }

    /// Clear both screens, history and parser state, retaining size and defaults.
    pub fn reset(&mut self) {
        self.engine.reset();
    }

    /// Live screen height.
    pub fn rows(&self) -> usize {
        self.engine.screen_lines()
    }
    /// Live screen width in terminal columns.
    pub fn columns(&self) -> usize {
        self.engine.columns()
    }
    /// Number of retained rows above the live screen.
    pub fn history_size(&self) -> usize {
        self.engine.history_size()
    }
    /// Number of addressable rows, including history.
    pub fn total_lines(&self) -> usize {
        self.history_size() + self.rows()
    }

    /// Read a physical row. Zero is the oldest retained row and
    /// [`Self::history_size`] is the first row of the live screen.
    /// Compact history rows may be decoded on demand.
    pub fn row(&self, index: usize) -> Option<Row<'_>> {
        (index < self.total_lines()).then(|| self.engine.row(index))
    }

    /// Export physical rows from history through the live screen, separated
    /// by newlines. Trailing blank screen rows are included.
    pub fn text(&self) -> String {
        let mut text = String::new();
        let mut cache = TextCache::default();
        for i in 0..self.total_lines() {
            if i != 0 {
                text.push('\n');
            }
            self.engine.push_line_text(i, &mut text, &mut cache);
        }
        text
    }

    /// Cursor position for painting, adjusted to the start of wide glyphs.
    pub fn cursor(&self) -> Cursor {
        let p = self.engine.display_cursor();
        Cursor {
            row: p.line as usize,
            column: p.column,
            visible: self.engine.modes().contains(ModeFlags::SHOW_CURSOR),
        }
    }

    /// Whether the alternate screen is active.
    pub fn is_alternate_screen(&self) -> bool {
        self.engine.modes().contains(ModeFlags::ALT_SCREEN)
    }
    /// Title last set by OSC 0 or 2.
    pub fn title(&self) -> Option<String> {
        self.engine.title()
    }
    /// Number of bells since the last reset.
    pub fn bell_count(&self) -> u64 {
        self.engine.bell_count()
    }
    /// Take pending OSC 52 writes. The library never modifies a system clipboard.
    /// The queue holds at most 1,024 requests and 4 MiB of decoded text.
    /// Once full or a write would exceed the budget, further requests are
    /// ignored until drained. A child-issued RIS preserves the queue.
    pub fn drain_clipboard_events(&mut self) -> Vec<TerminalClipboardEvent> {
        self.engine.drain_clipboard_events()
    }
    /// Take the changes to the live grid accumulated since the last call.
    pub fn take_damage(&mut self) -> TerminalDamage {
        self.engine.take_damage()
    }
}

impl Row<'_> {
    /// One cell per terminal column, including wide glyph spacers.
    #[inline]
    pub fn cells(&self) -> &[Cell] {
        RowRead::cells(self)
    }
    /// Whether this row continues on the following physical row.
    #[inline]
    pub fn wrapped(&self) -> bool {
        RowRead::wrapped(self)
    }
}

impl Cell {
    /// Base scalar of the glyph. Blanks have a space as their base.
    #[inline]
    pub fn character(&self) -> char {
        self.ch()
    }
    /// Remaining scalars in the glyph, in display order.
    #[inline]
    pub fn combining(&self) -> &[char] {
        self.zerowidth()
    }
    /// Cell attributes, including wide glyph and spacer flags.
    #[inline]
    pub fn attributes(&self) -> CellAttrs {
        self.attrs()
    }
    /// Unresolved foreground color.
    #[inline]
    pub fn foreground(&self) -> CellColor {
        self.fg()
    }
    /// Unresolved background color.
    #[inline]
    pub fn background(&self) -> CellColor {
        self.bg()
    }
    /// Explicit underline color, if set.
    #[inline]
    pub fn underline(&self) -> Option<CellColor> {
        self.underline_color()
    }
}

// This host does not need shell-integration anchors or program metadata.
struct Replies<F>(F);
enum NoAnchor {}
impl EngineAnchor for NoAnchor {
    fn kind(&self) -> AnchorKind {
        match *self {}
    }
}
impl<F: FnMut(&[u8])> EngineObserver for Replies<F> {
    type Anchor = NoAnchor;
    fn respond(&mut self, b: Vec<u8>) {
        (self.0)(&b);
    }
    fn ordered_reply(&mut self, b: Vec<u8>) {
        self.respond(b);
    }
    fn grid_step(&mut self, _: GridStep) {}
    fn osc(&mut self, _: &[&[u8]]) {}
    fn xtversion_query(&mut self) {}
    fn pointer_reset(&mut self) {}
    fn alternate_screen(&mut self, _: bool) {}
    fn wants_anchor(&self) -> bool {
        false
    }
    fn take_anchor(&mut self) -> Option<NoAnchor> {
        None
    }
    fn anchor(&mut self, a: NoAnchor, _: Option<CursorAnchor>) {
        match a {}
    }
}
