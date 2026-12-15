//! Replay streams: terminal state written back out as VT bytes, for any engine.

use std::io::{self, Write};
use unicode_width::UnicodeWidthChar;

use super::engine::{
    CellAttrs, CellColor, CellRead, Charsets, CursorTemplate, LinkRead, ModeFlags, NamedColor,
    RowRead, TerminalEngine,
};

/// Only the suffix starting at the last ESC can still be open. Keep
/// resumable syntax, never a string payload or an executed C0 control.
#[derive(Default)]
pub(super) struct ReplayTail {
    utf8: Utf8Tail,
    prefix: [u8; 32],
    len: usize,
    control: Control,
}

#[derive(Default, PartialEq)]
enum Control {
    #[default]
    Ground,
    Escape,
    Intermediate,
    Csi,
    BellTerminated,
    String,
}

impl ReplayTail {
    pub(super) fn observe(&mut self, bytes: &[u8], last_escape: Option<usize>) {
        use Control::*;
        self.utf8.observe(bytes);
        let suffix = if let Some(i) = last_escape {
            // The common case is a complete CSI followed by printable
            // output. A final byte anywhere in its body closes the CSI.
            if let [b'[', .., 0x40..=0x7e] = bytes[i + 1..] {
                self.control = Ground;
                return;
            }
            self.control = Escape;
            self.len = 1;
            self.prefix[0] = 0x1b;
            &bytes[i + 1..]
        } else if self.control == Ground {
            return;
        } else {
            bytes
        };
        for (i, &b) in suffix.iter().enumerate() {
            self.control = match (&self.control, b) {
                // A string can span megabytes of graphics data. No ESC
                // remains in the suffix, so only check for cancellation
                // or an accepted BEL terminator.
                (BellTerminated | String, _) => {
                    let end = if self.control == BellTerminated {
                        memchr::memchr3(0x07, 0x18, 0x1a, &suffix[i..])
                    } else {
                        memchr::memchr2(0x18, 0x1a, &suffix[i..])
                    };
                    if end.is_some() {
                        self.control = Ground;
                    }
                    return;
                }
                (_, 0x18 | 0x1a) => Ground,
                (_, 0..=0x1f | 0x7f) => continue,
                (Escape, b'[') => Csi,
                (Escape, b']') => BellTerminated,
                (Escape, b'_') if cfg!(feature = "terminal-core-images") => BellTerminated,
                (Escape, b'P' | b'X' | b'^' | b'_') => String,
                (Escape | Intermediate, 0x20..=0x2f) => Intermediate,
                (Csi, 0x20..=0x3f) => Csi,
                _ => Ground,
            };
            if self.control == Ground {
                break;
            }
            if let Some(slot) = self.prefix.get_mut(self.len) {
                *slot = b;
                self.len += 1;
            } else {
                self.len = self.prefix.len() + 1;
            }
        }
    }

    pub(super) fn pending(&self) -> bool {
        matches!(self.control, Control::BellTerminated | Control::String)
            || (self.control != Control::Ground && self.len > self.prefix.len())
    }

    pub(super) fn incomplete(&self) -> &[u8] {
        if self.control == Control::Ground {
            self.utf8.incomplete()
        } else if self.pending() {
            &[]
        } else {
            &self.prefix[..self.len]
        }
    }
}

/// The grid cannot represent an incomplete UTF-8 scalar. A resync at a
/// PTY read boundary must give the receiver its prefix before the next
/// read. Save only the last three bytes and validate them at export.
#[derive(Default)]
struct Utf8Tail([u8; 3]);

impl Utf8Tail {
    pub(super) fn observe(&mut self, bytes: &[u8]) {
        self.0 = match *bytes {
            [.., 0..=127] => [0; 3],
            [.., a, b, c] => [a, b, c],
            [b, c] => [self.0[2], b, c],
            [c] => [self.0[1], self.0[2], c],
            [] => return,
        };
    }

    pub(super) fn incomplete(&self) -> &[u8] {
        if let Some(i) = self.0.iter().rposition(|b| matches!(b, 0xc2..=0xf4))
            && let Err(err) = str::from_utf8(&self.0[i..])
            && err.valid_up_to() == 0
            && err.error_len().is_none()
        {
            return &self.0[i..];
        }
        &[]
    }
}

/// Write the active screen of `engine` as a repaint: text, styles and hyperlinks.
///
/// `include_scrollback` starts from the oldest history line instead of the top of the live
/// screen. `before_line` runs before each row with the row's index in the written range and
/// whether the previous row ended in a soft wrap.
///
/// RIS already blanks the primary grid. Avoid ED 2 there because Alacritty
/// would scroll the cleared viewport into history, adding a phantom row.
pub(super) fn write_grid_repaint<E: TerminalEngine, W: Write>(
    engine: &E,
    writer: &mut W,
    include_scrollback: bool,
    mut before_line: impl FnMut(&mut W, usize, bool) -> io::Result<()>,
) -> io::Result<()> {
    let history = engine.history_size();
    let start = if include_scrollback { 0 } else { history };
    let end = history + engine.screen_lines();
    writer.write_all(b"\x1b[0m\x1b[H")?;
    if include_scrollback {
        write_tabs(engine, writer)?;
    }
    if !include_scrollback && engine.modes().contains(ModeFlags::ALT_SCREEN) {
        // The receiving engine may fill the alternate grid with the primary
        // cursor's background on DECSET 1049, whichever engine exported it.
        // Clear it after SGR 0 so omitted blanks keep the default background,
        // including cells added by a resize or retained from mode 47.
        // DECSET 1049 copies the primary cursor's designations and shift.
        writer.write_all(RESET_CHARSETS)?;
        writer.write_all(b"\x1b[2J")?;
    }
    let mut style = ReplayStyle::default();
    let mut hyperlink: Option<E::Link> = None;
    let mut pending_wrap = false;
    let mut pending_padding = false;
    let mut finish_cluster = false;
    let mut used_saved_cursor = false;
    let mut tab_on_padding = false;
    // The receiver may reset DEC 2027 to a different value. Establish it
    // explicitly before the first glyph whose width could depend on it.
    let modes = engine.replay_grapheme_modes();
    let mut clustered = None;

    let mut template = StyledLine::default();
    let mut cache = super::engine::TextCache::default();
    let mut plain = String::new();
    for absolute in start..end {
        before_line(writer, absolute - start, pending_wrap)?;
        if finish_cluster {
            // The first glyph of this row must not extend a joiner or an
            // unpaired regional indicator still under the pending cursor.
            // Commit the wrap with an independent blank, then overwrite it.
            if style != ReplayStyle::default() {
                ReplayStyle::default().transition(style, writer)?;
                style = ReplayStyle::default();
            }
            writer.write_all(b" \r")?;
            finish_cluster = false;
        }
        // Every hard line break below restores default SGR. A preceding
        // hyperlink or pending wrap still needs the ordinary cell path.
        if absolute < history && !pending_wrap && hyperlink.is_none() {
            if clustered != Some(true)
                && let Some(patch) = engine.replay_patch(absolute)
                && template.write(writer, patch, || engine.row(absolute))?
            {
                continue;
            }
            plain.clear();
            // In cluster mode even an unmarked Unicode glyph can
            // require a mode switch after the preceding cell.
            if engine.plain_replay_row(absolute, &mut plain, &mut cache, &mut clustered) {
                plain.push_str("\r\n");
                writer.write_all(plain.as_bytes())?;
                continue;
            }
        }
        let row = engine.row(absolute);
        let cells = row.cells();
        let wrapline = row.wrapped();
        let erased_wrap = pending_padding && commit_erased_wrap(writer, cells, &mut style)?;
        pending_padding = false;
        // Columns to print again after the row to recreate its wrap flag.
        let mut rewrap = 0;
        if wrapline && modes.is_some() {
            if absolute + 1 == end && engine.screen_lines() >= 3 {
                // Below a scrolling region, wrapping on the last row
                // returns to that same row. Printing the last cell detaches
                // an old wrap, so repaint the row first and then print its
                // first glyph again: the autowrap sets the flag and the
                // glyph lands on itself. DECSTBM homes the cursor.
                if pending_wrap && !erased_wrap {
                    // Commit the previous line before DECSTBM cancels its
                    // deferred advance. Only a wide glyph recreates padding
                    // if the previous line ended one column short.
                    let lead = if prev_row_has_leading_spacer(engine, 0, absolute) {
                        "界"
                    } else {
                        " "
                    };
                    writer.write_all(lead.as_bytes())?;
                }
                let width = cells.first().map_or(1, |cell| {
                    1 + usize::from(cell.attrs().contains(CellAttrs::WIDE_CHAR))
                });
                if width < cells.len() {
                    rewrap = width;
                }
                let y = engine.screen_lines();
                write!(writer, "\x1b[1;{}r\x1b[{y};1H", y - 1)?;
            } else if absolute + 1 < end {
                // A leading spacer is padding, not the end of a cluster.
                finish_cluster = cells
                    .iter()
                    .rev()
                    .find(|c| !c.attrs().contains(CellAttrs::WIDE_CHAR_SPACER))
                    .is_some_and(|c| {
                        c.zerowidth().last() == Some(&'\u{200d}')
                            || matches!(c.ch(), '\u{1f1e6}'..='\u{1f1ff}')
                                && c.zerowidth().is_empty()
                    });
            }
        }
        // Autowrap at the bottom creates a new row using the background of
        // its first glyph. Restore default blanks after a colored continuation.
        let colored_wrap = pending_wrap
            && absolute - start >= engine.screen_lines()
            && cells
                .first()
                .is_some_and(|cell| cell.bg() != CellColor::BACKGROUND);
        let end_col = if wrapline || colored_wrap {
            cells.len()
        } else {
            cells
                .iter()
                // Keep tabs, hyperlinks and stored SGR even on trailing blanks
                // that text trimming treats as empty.
                .rposition(|cell| {
                    !cell.is_empty()
                        || cell.ch() == '\t'
                        || cell.hyperlink().is_some()
                        || ReplayStyle::of_cell(cell) != ReplayStyle::default()
                })
                // Only printing the next cell commits a pending soft wrap.
                // Keep one blank even when an edit erased the entire continuation.
                .map_or(usize::from(pending_wrap && !cells.is_empty()), |col| {
                    col + 1
                })
        };
        for col in (0..end_col).chain(0..rewrap) {
            let cell = &cells[col];
            if cell.attrs().contains(CellAttrs::WIDE_CHAR_SPACER) {
                continue;
            }
            let next_hyperlink = cell.hyperlink();
            if next_hyperlink != hyperlink {
                write_replay_hyperlink(writer, next_hyperlink.as_ref())?;
                hyperlink = next_hyperlink;
            }
            let next_style = ReplayStyle::of_cell(cell);
            if next_style != style {
                next_style.transition(style, writer)?;
                style = next_style;
            }
            if cell.attrs().contains(CellAttrs::LEADING_WIDE_CHAR_SPACER) {
                // Keep the padding's pen and link until the next row. A
                // narrow edit can later expose both, including a hidden HT.
                pending_padding = wrapline;
                tab_on_padding = cell.ch() == '\t';
                continue;
            }
            if modes.is_some() && check_clustering(cell, cells[..col].last(), clustered) {
                let needed = needs_clustering(cell);
                if Some(needed) != clustered {
                    write_dec_mode(writer, 2027, needed)?;
                    clustered = Some(needed);
                }
            }
            // HT annotates an existing blank on some engines. Paint the
            // cell first so it carries the right pen, marks and pending wrap.
            let tab = cell.ch() == '\t';
            // After reflow a text-presentation glyph can occupy only the
            // final column. Keep its initially wide base here until VS15.
            let narrow_margin = clustered == Some(true)
                && col > 0
                && col + 1 == cells.len()
                && !cell.attrs().contains(CellAttrs::WIDE_CHAR)
                && cell.ch().width() == Some(2);
            if narrow_margin {
                writer.write_all(b"\x1b[?7l")?;
            }
            write_row_cell(
                writer,
                cell,
                clustered == Some(true) && follows_joiner(&cells[..col]),
                erased_wrap && col == 0,
            )?;
            if narrow_margin {
                writer.write_all(b"\x1b[?7h")?;
            }
            if tab_on_padding && engine.screen_lines() > 1 {
                write!(writer, "\x1b7\x1b[A\x1b[{}G\t\x1b8", cells.len())?;
                tab_on_padding = false;
                used_saved_cursor = true;
            }
            if tab && wrapline && col + 1 == cells.len() {
                // HT with a pending wrap would not mark the blank.
                // Save that wrap with DECSC, cancel it with CUF
                // (clamped at the margin), annotate, then restore it with DECRC.
                // This must happen before the row can scroll into history.
                writer.write_all(b"\x1b7\x1b[C\t\x1b8")?;
                used_saved_cursor = true;
            } else if tab {
                // Return to the next column regardless of the tab stops.
                write!(writer, "\x1b[{}G\t\x1b[{}G", col + 1, col + 2)?;
            }
        }
        if rewrap > 0 {
            writer.write_all(b"\x1b[r")?;
        }
        pending_wrap = wrapline;
        if absolute + 1 != end && !wrapline {
            if style != ReplayStyle::default() {
                ReplayStyle::default().transition(style, writer)?;
                style = ReplayStyle::default();
            }
            writer.write_all(b"\r\n")?;
        }
    }
    if hyperlink.is_some() {
        write_replay_hyperlink::<_, E::Link>(writer, None)?;
    }
    if let Some((reset, active)) = modes {
        let restore = match clustered {
            Some(last) => active != last,
            // Default ASCII replay stays byte-identical across engines.
            None => reset || active,
        };
        if restore {
            write_dec_mode(writer, 2027, active)?;
        }
    }
    if style.attrs.contains(CellAttrs::PROTECTED) {
        write_protection(writer, false)?;
    }
    writer.write_all(b"\x1b[0m")?;
    if used_saved_cursor {
        // Recreate the reset saved cursor before write_cursor installs the
        // live one. A later DECRC must not revive our temporary pending wrap.
        writer.write_all(b"\x1b[H\x1b7")?;
    }
    Ok(())
}

/// Minimal read-only view of a primary scrollback ring needed by [`write_history_repaint`].
#[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
pub(super) trait HistoryReplaySource {
    type Cell: CellRead;
    type Row<'a>: RowRead<Cell = Self::Cell>
    where
        Self: 'a;

    fn history_size(&self) -> usize;
    fn row(&self, i: usize) -> Self::Row<'_>;
    fn replay_patch(&self, i: usize) -> Option<super::engine::ReplayPatch<'_>>;
    fn plain_replay_row<'a>(
        &'a self,
        i: usize,
        out: &mut String,
        cache: &mut super::engine::TextCache<'a>,
        clustered: &mut Option<bool>,
    ) -> bool;
    fn tabs(&self) -> &[bool];
}

/// Write only the primary scrollback rows `0..history` as a VT stream suitable for replaying into
/// a fresh 1-row `NativeEngine` (`TLVH` v1 history snapshot).
///
/// Every emitted row is terminated so it scrolls off the 1-row scratch viewport into its
/// scrollback ring (non-wrapped rows end with `\r\n`, and a soft-wrapped final history row is
/// committed with a single trailing space or wide glyph when ending in a leading wide spacer).
#[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
pub(super) fn write_history_repaint<S: HistoryReplaySource, W: Write>(
    source: &S,
    writer: &mut W,
) -> io::Result<()> {
    let history = source.history_size();
    if history == 0 {
        return Ok(());
    }
    write_tabs_slice(source.tabs(), writer)?;

    let mut style = ReplayStyle::default();
    let mut hyperlink: Option<<S::Cell as CellRead>::Link> = None;
    let mut pending_wrap = false;
    let mut pending_padding = false;
    let mut finish_cluster = false;
    let mut clustered = None;
    let mut template = StyledLine::default();
    let mut cache = super::engine::TextCache::default();
    let mut plain = String::new();

    for absolute in 0..history {
        if finish_cluster {
            if style != ReplayStyle::default() {
                ReplayStyle::default().transition(style, writer)?;
                style = ReplayStyle::default();
            }
            writer.write_all(b" \r")?;
            finish_cluster = false;
        }
        if !pending_wrap && hyperlink.is_none() {
            if clustered != Some(true)
                && let Some(patch) = source.replay_patch(absolute)
                && template.write(writer, patch, || source.row(absolute))?
            {
                continue;
            }
            plain.clear();
            if source.plain_replay_row(absolute, &mut plain, &mut cache, &mut clustered) {
                plain.push_str("\r\n");
                writer.write_all(plain.as_bytes())?;
                continue;
            }
        }
        let row = source.row(absolute);
        let cells = row.cells();
        let wrapline = row.wrapped();
        let erased_wrap = pending_padding && commit_erased_wrap(writer, cells, &mut style)?;
        pending_padding = false;
        if wrapline {
            finish_cluster = cells
                .iter()
                .rev()
                .find(|c| !c.attrs().contains(CellAttrs::WIDE_CHAR_SPACER))
                .is_some_and(|c| {
                    c.zerowidth().last() == Some(&'\u{200d}')
                        || matches!(c.ch(), '\u{1f1e6}'..='\u{1f1ff}') && c.zerowidth().is_empty()
                });
        }
        // On a 1-row scratch receiver every row after row 0 wraps at the bottom row, creating a
        // new row filled with its first glyph's background color.
        let colored_wrap = pending_wrap
            && absolute >= 1
            && cells
                .first()
                .is_some_and(|cell| cell.bg() != CellColor::BACKGROUND);
        let end_col = if wrapline || colored_wrap {
            cells.len()
        } else {
            cells
                .iter()
                .rposition(|cell| {
                    !cell.is_empty()
                        || cell.ch() == '\t'
                        || cell.hyperlink().is_some()
                        || ReplayStyle::of_cell(cell) != ReplayStyle::default()
                })
                .map_or(usize::from(pending_wrap && !cells.is_empty()), |col| {
                    col + 1
                })
        };
        for (col, cell) in cells[..end_col].iter().enumerate() {
            if cell.attrs().contains(CellAttrs::WIDE_CHAR_SPACER) {
                continue;
            }
            let next_hyperlink = cell.hyperlink();
            if next_hyperlink != hyperlink {
                write_replay_hyperlink(writer, next_hyperlink.as_ref())?;
                hyperlink = next_hyperlink;
            }
            let next_style = ReplayStyle::of_cell(cell);
            if next_style != style {
                next_style.transition(style, writer)?;
                style = next_style;
            }
            if cell.attrs().contains(CellAttrs::LEADING_WIDE_CHAR_SPACER) {
                pending_padding = wrapline;
                continue;
            }
            if check_clustering(cell, cells[..col].last(), clustered) {
                let needed = needs_clustering(cell);
                if Some(needed) != clustered {
                    write_dec_mode(writer, 2027, needed)?;
                    clustered = Some(needed);
                }
            }
            let tab = cell.ch() == '\t';
            let narrow_margin = clustered == Some(true)
                && col > 0
                && col + 1 == cells.len()
                && !cell.attrs().contains(CellAttrs::WIDE_CHAR)
                && cell.ch().width() == Some(2);
            if narrow_margin {
                writer.write_all(b"\x1b[?7l")?;
            }
            write_row_cell(
                writer,
                cell,
                clustered == Some(true) && follows_joiner(&cells[..col]),
                erased_wrap && col == 0,
            )?;
            if narrow_margin {
                writer.write_all(b"\x1b[?7h")?;
            }
            if tab && wrapline && col + 1 == cells.len() {
                writer.write_all(b"\x1b7\x1b[C\t\x1b8")?;
            } else if tab {
                write!(writer, "\x1b[{}G\t\x1b[{}G", col + 1, col + 2)?;
            }
        }
        pending_wrap = wrapline;
        if !wrapline {
            if style != ReplayStyle::default() {
                ReplayStyle::default().transition(style, writer)?;
                style = ReplayStyle::default();
            }
            writer.write_all(b"\r\n")?;
        }
    }
    if pending_padding {
        // Commit the last history row using the original padding's pen.
        writer.write_all("界".as_bytes())?;
    }
    if hyperlink.is_some() {
        write_replay_hyperlink::<_, <S::Cell as CellRead>::Link>(writer, None)?;
    }
    if style != ReplayStyle::default() {
        ReplayStyle::default().transition(style, writer)?;
    }
    if pending_wrap && !pending_padding {
        writer.write_all(b" ")?;
    }
    Ok(())
}

fn write_tabs<E: TerminalEngine, W: Write>(engine: &E, writer: &mut W) -> io::Result<()> {
    let Some(state) = engine.replay_state() else {
        return Ok(());
    };
    write_tabs_slice(&state.tabs, writer)
}

fn write_tabs_slice<W: Write>(tabs: &[bool], writer: &mut W) -> io::Result<()> {
    if !tabs
        .iter()
        .enumerate()
        .any(|(col, &stop)| stop != col.is_multiple_of(8))
    {
        return Ok(());
    }
    writer.write_all(b"\x1b[3g")?;
    for (col, &stop) in tabs.iter().enumerate() {
        if stop {
            write!(writer, "\x1b[{}G\x1bH", col + 1)?;
        }
    }
    writer.write_all(b"\x1b[H")
}

pub(super) fn check_clustering<C: CellRead>(
    cell: &C,
    previous: Option<&C>,
    clustered: Option<bool>,
) -> bool {
    !cell.zerowidth().is_empty()
        || matches!(cell.ch(), '\u{1f1e6}'..='\u{1f1ff}' | '\u{1f3fb}'..='\u{1f3ff}')
        || (clustered == Some(true)
            && !cell.ch().is_ascii()
            // Standalone glyphs have the same width in either mode.
            // A spacer would hide the actual preceding cluster.
            && !previous.is_some_and(|prev|
                !prev.attrs().intersects(CellAttrs::SPACERS)
                && super::engine::simple_grapheme_break(prev, cell.ch())))
}

/// Use scalar mode for separate cells even when a neighboring glyph could
/// join them. A width change (VS15/VS16 or a regional indicator) or a
/// nonzero-width suffix (flags, modifiers and ZWJ emoji) requires mode 2027.
pub(super) fn needs_clustering(cell: &impl CellRead) -> bool {
    let wide = cell.attrs().contains(CellAttrs::WIDE_CHAR);
    wide != (cell.ch().width() == Some(2))
        || cell
            .zerowidth()
            .iter()
            .any(|c| c.width().is_some_and(|width| width != 0))
}

const RESET_CHARSETS: &[u8] = b"\x0f\x1b(B\x1b)B\x1b*B\x1b+B";

impl Charsets {
    /// Repainted glyphs are already mapped. Enable DEC graphics only
    /// after painting, including any redraw to restore a pending wrap.
    fn write(self, writer: &mut impl Write) -> io::Result<()> {
        for (slot, graphics) in self.graphics.into_iter().enumerate() {
            if graphics {
                writer.write_all(&[0x1b, b'(' + slot as u8, b'0'])?;
            }
        }
        writer.write_all(match self.active {
            1 => b"\x0e",
            2 => b"\x1bn",
            3 => b"\x1bo",
            _ => b"",
        })
    }

    fn reset(self, writer: &mut impl Write) -> io::Result<()> {
        if self != Self::default() {
            writer.write_all(RESET_CHARSETS)?;
        }
        Ok(())
    }
}

/// Install DECSC first. A later CUP or DECOM resets the live pending wrap,
/// so restoring the actual printing position is the last cursor operation.
pub(super) fn write_cursor<E: TerminalEngine, W: Write>(
    engine: &E,
    writer: &mut W,
    rows: u16,
    cols: u16,
    visible: bool,
) -> io::Result<()> {
    let state = engine.replay_state();
    let history = engine.history_size();
    let modes = engine.replay_grapheme_modes();
    let tabs = state.as_ref().map(|s| s.tabs.as_slice());
    let mut origin = None;
    let place = |writer: &mut W,
                 point: super::engine::GridPoint,
                 pending: bool,
                 origin: Option<usize>,
                 pen: &CursorTemplate<E::Link>| {
        let y = (point.line.max(0) as usize).min(rows as usize - 1);
        let x = point.column.min(cols as usize - 1);
        let top = origin.unwrap_or(0);
        let row = y.saturating_sub(top) + 1;
        let mut placed = false;
        if pending {
            let line = engine.row(history + y);
            placed = write_pending(
                writer,
                line.cells(),
                row,
                x,
                modes,
                tabs,
                false,
                false,
                line.wrapped(),
            )?;
            // IND and RI preserve the pending advance in Native. If a
            // width-changing glyph straddles the margin, use an adjacent
            // row instead of corrupting the glyph by printing it again.
            if !placed
                && let Some(s) = &state
                && s.margins.contains(&y)
            {
                for (other, motion) in [(y.wrapping_sub(1), b"\x1bD"), (y + 1, b"\x1bM")] {
                    if !s.margins.contains(&other) {
                        continue;
                    }
                    let line = engine.row(history + other);
                    if write_pending(
                        writer,
                        line.cells(),
                        other - top + 1,
                        x,
                        modes,
                        tabs,
                        false,
                        false,
                        line.wrapped(),
                    )? {
                        writer.write_all(motion)?;
                        placed = true;
                        break;
                    }
                }
            }
            if !placed {
                let prev_leading = prev_row_has_leading_spacer(engine, history, y);
                placed = write_pending(
                    writer,
                    line.cells(),
                    row,
                    x,
                    modes,
                    tabs,
                    true,
                    prev_leading,
                    line.wrapped(),
                )?;
            }
        }
        if !placed {
            write!(writer, "\x1b[{row};{}H", x + 1)?;
            if pending && modes.is_some() {
                // A tab or wrap spacer can leave no safe glyph to redraw.
                // Keep CUP for receivers that ignore DECRSPS. Sflag bit 3
                // restores the deferred advance, bit 0 preserves DECOM.
                let flags = if origin.is_some() { 'I' } else { 'H' };
                write!(
                    writer,
                    "\x1bP1$t{row};{};1;@;@;{flags};0;2;@;BBBB\x1b\\",
                    x + 1
                )?;
            }
        }
        ReplayStyle::of_template(pen).transition(ReplayStyle::default(), writer)?;
        write_replay_hyperlink(writer, pen.hyperlink.as_ref())
    };

    if let Some(saved) = engine.saved_cursor() {
        place(writer, saved.point, saved.pending_wrap, None, &saved.pen)?;
        saved.charsets.write(writer)?;
        writer.write_all(b"\x1b7")?;
        if saved.pen.attrs.contains(CellAttrs::PROTECTED) {
            write_protection(writer, false)?;
        }
        saved.charsets.reset(writer)?;
    }
    // Avoid restricting or shifting the alternate grid during its repaint.
    let active_modes = state.as_ref().filter(|_| visible);
    if let Some(s) = active_modes {
        if s.margins != (0..rows as usize) {
            write!(writer, "\x1b[{};{}r", s.margins.start + 1, s.margins.end)?;
        }
        // DECRC can leave a cursor outside the current margins. In
        // that case DECOM would clamp CUP onto a different row.
        if s.origin && s.margins.contains(&(engine.cursor().line.max(0) as usize)) {
            write_dec_mode(writer, 6, true)?;
            origin = Some(s.margins.start);
        }
    }
    place(
        writer,
        engine.cursor(),
        engine.pending_wrap(),
        origin,
        &engine.cursor_template(),
    )?;
    engine.charsets().write(writer)?;
    if visible {
        if engine.insert_mode() {
            writer.write_all(b"\x1b[4h")?;
        }
        if engine.newline_mode() {
            writer.write_all(b"\x1b[20h")?;
        }
    }
    Ok(())
}

fn has_tab_stop(tabs: Option<&[bool]>, col: usize) -> bool {
    tabs.map_or_else(
        || col.is_multiple_of(8),
        |stops| stops.get(col).copied().unwrap_or(false),
    )
}

fn prev_row_has_leading_spacer<E: TerminalEngine>(engine: &E, history: usize, y: usize) -> bool {
    (history + y).checked_sub(1).is_some_and(|prev| {
        engine
            .row(prev)
            .cells()
            .last()
            .is_some_and(|cell| cell.attrs().contains(CellAttrs::LEADING_WIDE_CHAR_SPACER))
    })
}

/// CUP alone cannot restore the deferred advance after the last column.
/// Redraw just the margin glyph under its original pen, then put the live
/// pen back. A right half must be redrawn starting at its leading cell.
#[allow(clippy::too_many_arguments)]
fn write_pending<W: Write>(
    writer: &mut W,
    cells: &[impl CellRead],
    row: usize,
    x: usize,
    modes: Option<(bool, bool)>,
    tabs: Option<&[bool]>,
    allow_complex: bool,
    prev_leading_spacer: bool,
    wrapped: bool,
) -> io::Result<bool> {
    // Printing the last cell detaches a soft-wrapped row from the next one.
    if wrapped {
        return Ok(false);
    }
    let last = cells.len() - 1;
    let start = last.saturating_sub(usize::from(
        cells[last].attrs().contains(CellAttrs::WIDE_CHAR_SPACER),
    ));
    let cell = &cells[start];
    let wide = cell.attrs().contains(CellAttrs::WIDE_CHAR);
    // Preserve structural padding and HT annotations that printing a space
    // would destroy. Never write an orphaned wide lead at the final column.
    if cell.attrs().intersects(CellAttrs::SPACERS) || cell.ch() == '\t' || (wide && start == last) {
        return Ok(false);
    }
    let width_mismatch = (cell.ch().width() == Some(2)) != (start != last);
    let wide_cluster = wide && !cell.zerowidth().is_empty();
    if (width_mismatch || wide_cluster) && !allow_complex {
        return Ok(false);
    }
    let narrow_margin = !wide && cell.ch().width() == Some(2);
    if narrow_margin && cell.zerowidth().first() != Some(&'\u{fe0e}') {
        return Ok(false);
    }
    let widened_narrow_base =
        wide && cell.ch().width() != Some(2) && !matches!(cell.ch(), '\u{1f1e6}'..='\u{1f1ff}');
    if start == 0 && widened_narrow_base && prev_leading_spacer {
        return Ok(false);
    }
    let temp_stop = x > 0 && x < last && !has_tab_stop(tabs, x);
    if temp_stop {
        write!(writer, "\x1b[{row};{}H\x1bH", x + 1)?;
    }
    write!(writer, "\x1b[{row};{}H", start + 1)?;
    ReplayStyle::of_cell(cell).transition(ReplayStyle::default(), writer)?;
    write_replay_hyperlink(writer, cell.hyperlink().as_ref())?;
    let clustered = needs_clustering(cell);
    let change = modes.is_some_and(|(_, active)| active != clustered);
    if change {
        write_dec_mode(writer, 2027, clustered)?;
    }
    let wrap_off = narrow_margin && start > 0;
    if wrap_off {
        // Clear any existing marks on the margin cell so re-emitting base + VS15
        // does not append a duplicate selector onto the repainted cluster.
        writer.write_all(b"\x1b[X\x1b[?7l")?;
    }
    write_cell_text(
        writer,
        cell,
        cell.ch(),
        clustered && follows_joiner(&cells[..start]),
    )?;
    if cell.attrs().contains(CellAttrs::PROTECTED) {
        write_protection(writer, false)?;
    }
    if wrap_off {
        writer.write_all(b"\x1b[?7h")?;
    }
    if change {
        write_dec_mode(writer, 2027, !clustered)?;
    }
    if x < last {
        let steps = (x + 1..last).filter(|&col| has_tab_stop(tabs, col)).count() + 1;
        write!(writer, "\x1b[{steps}Z")?;
        if temp_stop {
            writer.write_all(b"\x1b[0g")?;
        }
    }
    Ok(true)
}

// A log often changes a few counters while repeating all its SGR. Encode
// one base per repaint, recording the byte range of each printable scalar.
// Keep the cache local so edits, reflow and eviction need no invalidation.
#[derive(Default)]
struct StyledLine<'a> {
    base: Option<&'a str>,
    bytes: Vec<u8>,
    positions: Vec<std::ops::Range<usize>>,
}

impl<'a> StyledLine<'a> {
    fn write<W: Write, R: RowRead>(
        &mut self,
        writer: &mut W,
        patch: super::engine::ReplayPatch<'a>,
        row: impl FnOnce() -> R,
    ) -> io::Result<bool> {
        if self.base.is_none_or(|base| !std::ptr::eq(base, patch.base)) {
            self.base = Some(patch.base);
            self.bytes.clear();
            self.positions.clear();
            self.encode(patch.base, &row())?;
        }
        // A trailing blank may change the length of the repaint. Anything
        // requiring a mode switch, link or positioned tab stays on cells.
        if self.bytes.is_empty() || patch.chars.iter().any(|c| !c.is_ascii_graphic()) {
            return Ok(false);
        }
        let mut start = 0;
        for (&col, &c) in patch.columns.iter().zip(patch.chars) {
            let at = &self.positions[usize::from(col)];
            writer.write_all(&self.bytes[start..at.start])?;
            writer.write_all(&[c as u8])?;
            start = at.end;
        }
        writer.write_all(&self.bytes[start..])?;
        Ok(true)
    }

    fn encode(&mut self, base: &str, row: &impl RowRead) -> io::Result<()> {
        if base.ends_with(' ') || base.bytes().any(|b| b < 32 || b == 127 || b >= 0xf0) {
            return Ok(());
        }
        let mut style = ReplayStyle::default();
        for (c, cell) in base.chars().zip(row.cells()) {
            if !cell.zerowidth().is_empty()
                || cell
                    .attrs()
                    .intersects(CellAttrs::SPACERS | CellAttrs::WIDE_CHAR)
                || cell.hyperlink().is_some()
            {
                self.bytes.clear();
                return Ok(());
            }
            let next = ReplayStyle::of_cell(cell);
            if style != next {
                next.transition(style, &mut self.bytes)?;
                style = next;
            }
            let start = self.bytes.len();
            self.bytes
                .extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
            self.positions.push(start..self.bytes.len());
        }
        if style != ReplayStyle::default() {
            ReplayStyle::default().transition(style, &mut self.bytes)?;
        }
        self.bytes.extend_from_slice(b"\r\n");
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ReplayStyle {
    fg: CellColor,
    bg: CellColor,
    attrs: CellAttrs,
    underline_color: Option<CellColor>,
}

impl Default for ReplayStyle {
    fn default() -> Self {
        Self {
            fg: CellColor::FOREGROUND,
            bg: CellColor::BACKGROUND,
            attrs: CellAttrs::empty(),
            underline_color: None,
        }
    }
}

/// The attributes a replay reproduces.
const REPLAY_ATTRS: CellAttrs = CellAttrs::from_bits_truncate(
    CellAttrs::BOLD.bits()
        | CellAttrs::DIM.bits()
        | CellAttrs::ITALIC.bits()
        | CellAttrs::ALL_UNDERLINES.bits()
        | CellAttrs::INVERSE.bits()
        | CellAttrs::HIDDEN.bits()
        | CellAttrs::STRIKEOUT.bits()
        | CellAttrs::PROTECTED.bits(),
);

const DEFAULT_SGR: &str = "\x1b[0;39;49m";

impl ReplayStyle {
    fn of_cell(cell: &impl CellRead) -> Self {
        Self {
            fg: cell.fg(),
            bg: cell.bg(),
            attrs: cell.attrs().intersection(REPLAY_ATTRS),
            underline_color: cell.underline_color(),
        }
    }

    fn of_template<L>(template: &CursorTemplate<L>) -> Self {
        Self {
            fg: template.fg,
            bg: template.bg,
            attrs: template.attrs.intersection(REPLAY_ATTRS),
            underline_color: template.underline_color,
        }
    }

    // DECSCA survives an SGR reset. Emit it only when protection changes
    // so ordinary replays remain byte-for-byte unchanged.
    fn transition<W: Write>(self, from: Self, writer: &mut W) -> io::Result<()> {
        let protected = self.attrs.contains(CellAttrs::PROTECTED);
        if protected != from.attrs.contains(CellAttrs::PROTECTED) {
            write_protection(writer, protected)?;
        }
        self.write_sgr(writer)
    }

    fn write_sgr<W: Write>(self, writer: &mut W) -> io::Result<()> {
        if self == Self::default() {
            return writer.write_all(DEFAULT_SGR.as_bytes());
        }
        // A reset, up to 16 attribute bytes, three truecolor parameters
        // (each at most ";38;2;255;255;255") and the final 'm'. Keep one
        // write per change even for an unbuffered replay destination.
        let mut bytes = [0; 80];
        let mut params = io::Cursor::new(&mut bytes[..]);
        params.write_all(b"\x1b[0")?;
        let attrs = self.attrs;
        if attrs.contains(CellAttrs::BOLD) {
            params.write_all(b";1")?;
        }
        if attrs.contains(CellAttrs::DIM) {
            params.write_all(b";2")?;
        }
        if attrs.contains(CellAttrs::ITALIC) {
            params.write_all(b";3")?;
        }
        if attrs.contains(CellAttrs::DOUBLE_UNDERLINE) {
            params.write_all(b";4:2")?;
        } else if attrs.contains(CellAttrs::UNDERCURL) {
            params.write_all(b";4:3")?;
        } else if attrs.contains(CellAttrs::DOTTED_UNDERLINE) {
            params.write_all(b";4:4")?;
        } else if attrs.contains(CellAttrs::DASHED_UNDERLINE) {
            params.write_all(b";4:5")?;
        } else if attrs.contains(CellAttrs::UNDERLINE) {
            params.write_all(b";4")?;
        }
        if attrs.contains(CellAttrs::INVERSE) {
            params.write_all(b";7")?;
        }
        if attrs.contains(CellAttrs::HIDDEN) {
            params.write_all(b";8")?;
        }
        if attrs.contains(CellAttrs::STRIKEOUT) {
            params.write_all(b";9")?;
        }
        write_color_sgr(&mut params, self.fg, 38)?;
        write_color_sgr(&mut params, self.bg, 48)?;
        if let Some(color) = self.underline_color {
            write_color_sgr(&mut params, color, 58)?;
        }
        params.write_all(b"m")?;
        let len = params.position() as usize;
        writer.write_all(&bytes[..len])
    }
}

pub(super) fn write_protection(writer: &mut impl Write, protected: bool) -> io::Result<()> {
    writer.write_all(if protected {
        b"\x1b[1\"q"
    } else {
        b"\x1b[0\"q"
    })
}

// Distinct log lines often have identical style sequences. Reuse the
// escape at each run position for this repaint only, checking the full
// pen on every hit. No references into history survive a repaint.
#[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
#[derive(Default)]
pub(super) struct SgrCache(Vec<(ReplayStyle, String)>);

#[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
impl SgrCache {
    fn sgr(&mut self, index: usize, style: ReplayStyle) -> Option<&str> {
        if style == ReplayStyle::default() {
            return Some(DEFAULT_SGR);
        }
        // A row alternating styles in every column must not grow
        // scratch storage with the terminal width.
        let index = index % 16;
        if self.0.len() <= index {
            self.0.resize_with(index + 1, Default::default);
        }
        let (last, text) = &mut self.0[index];
        if *last != style {
            let mut bytes = std::mem::take(text).into_bytes();
            bytes.clear();
            style.write_sgr(&mut bytes).ok()?;
            *text = String::from_utf8(bytes).ok()?;
            *last = style;
        }
        Some(text)
    }

    pub(super) fn push_runs<C: CellRead>(
        &mut self,
        out: &mut String,
        text: &str,
        runs: impl Iterator<Item = (std::ops::Range<usize>, C)>,
        append: impl Fn(&mut String, &str),
    ) -> bool {
        let mut style = ReplayStyle::default();
        let mut pos = 0;
        for (index, (range, cell)) in runs.enumerate() {
            if pos < range.start {
                if style != ReplayStyle::default() {
                    out.push_str(DEFAULT_SGR);
                }
                style = ReplayStyle::default();
                append(out, &text[pos..range.start]);
            }
            let next = ReplayStyle::of_cell(&cell);
            if next != style {
                let Some(sgr) = self.sgr(index, next) else {
                    return false;
                };
                out.push_str(sgr);
                style = next;
            }
            pos = range.end;
            append(out, &text[range]);
        }
        if style != ReplayStyle::default() {
            out.push_str(DEFAULT_SGR);
        }
        append(out, &text[pos..]);
        true
    }
}

pub(super) fn write_dec_mode<W: Write>(writer: &mut W, mode: u16, enabled: bool) -> io::Result<()> {
    let suffix = if enabled { 'h' } else { 'l' };
    write!(writer, "\x1b[?{mode}{suffix}")
}

// Reflow can place two independent clusters side by side, even if the
// first ends in a joiner. Ignore the second column of its wide glyph.
fn follows_joiner(before: &[impl CellRead]) -> bool {
    before
        .iter()
        .rev()
        .find(|c| !c.attrs().contains(CellAttrs::WIDE_CHAR_SPACER))
        .is_some_and(|c| c.zerowidth().last() == Some(&'\u{200d}'))
}

// After erasing the first glyph of a continuation, its previous row may
// still end one column short. Recreate that wrap using the padding's pen,
// then erase the temporary glyph and any background from scrolling.
fn commit_erased_wrap(
    writer: &mut impl Write,
    cells: &[impl CellRead],
    style: &mut ReplayStyle,
) -> io::Result<bool> {
    if cells
        .first()
        .is_none_or(|cell| cell.attrs().contains(CellAttrs::WIDE_CHAR))
    {
        return Ok(false);
    }
    writer.write_all("界\r".as_bytes())?;
    if *style != ReplayStyle::default() {
        ReplayStyle::default().transition(*style, writer)?;
        *style = ReplayStyle::default();
    }
    writer.write_all(b"\x1b[K")?;
    Ok(true)
}

fn write_row_cell<W: Write>(
    writer: &mut W,
    cell: &impl CellRead,
    separate: bool,
    erased_wrap: bool,
) -> io::Result<()> {
    let ch = if cell.ch() == '\t' { ' ' } else { cell.ch() };
    if erased_wrap && ch == ' ' && cell.zerowidth().is_empty() {
        // Restore the erase background without printing a replacement
        // space, which would turn the preceding padding into a real cell.
        return writer.write_all(b"\x1b[X\x1b[C");
    }
    write_cell_text(writer, cell, ch, separate)
}

fn write_cell_text<W: Write>(
    writer: &mut W,
    cell: &impl CellRead,
    ch: char,
    separate: bool,
) -> io::Result<()> {
    // Print the independent base in scalar mode so GB11 cannot steal
    // it. Enable clustering again before any width-changing suffix.
    // Regional indicators need mode 2027 for their initial width.
    let split = separate && !ch.is_ascii() && !matches!(ch, '\u{1f1e6}'..='\u{1f1ff}');
    if split {
        write_dec_mode(writer, 2027, false)?;
    }
    let mut buf = [0; 4];
    writer.write_all(ch.encode_utf8(&mut buf).as_bytes())?;
    if split {
        write_dec_mode(writer, 2027, true)?;
    }
    for ch in cell.zerowidth() {
        writer.write_all(ch.encode_utf8(&mut buf).as_bytes())?;
    }
    Ok(())
}

fn write_replay_hyperlink<W: Write, L: LinkRead>(
    writer: &mut W,
    hyperlink: Option<&L>,
) -> io::Result<()> {
    writer.write_all(b"\x1b]8;;")?;
    if let Some(hyperlink) = hyperlink {
        writer.write_all(hyperlink.uri().as_bytes())?;
    }
    writer.write_all(b"\x1b\\")
}

fn write_color_sgr(writer: &mut impl Write, color: CellColor, code: u8) -> io::Result<()> {
    match color {
        CellColor::Named(named) if code == 58 => {
            if let Some(index) = named_color_index(named) {
                write!(writer, ";58;5;{index}")?;
            }
            Ok(())
        }
        CellColor::Named(named) => write!(writer, ";{}", named_color_sgr(named, code == 38)),
        CellColor::Indexed(index) => write!(writer, ";{code};5;{index}"),
        CellColor::Rgb(r, g, b) => write!(writer, ";{code};2;{r};{g};{b}"),
    }
}

fn named_color_sgr(color: NamedColor, foreground: bool) -> u16 {
    let ansi = |base: u16| if foreground { base } else { base + 10 };
    match color {
        NamedColor::Foreground | NamedColor::BrightForeground | NamedColor::DimForeground => 39,
        NamedColor::Background => 49,
        NamedColor::Cursor => ansi(39),
        _ => match named_color_index(color) {
            Some(index @ 0..=7) => ansi(30 + u16::from(index)),
            Some(index) => ansi(90 + u16::from(index - 8)),
            None => ansi(39),
        },
    }
}

fn named_color_index(color: NamedColor) -> Option<u8> {
    match color {
        NamedColor::Black | NamedColor::DimBlack => Some(0),
        NamedColor::Red | NamedColor::DimRed => Some(1),
        NamedColor::Green | NamedColor::DimGreen => Some(2),
        NamedColor::Yellow | NamedColor::DimYellow => Some(3),
        NamedColor::Blue | NamedColor::DimBlue => Some(4),
        NamedColor::Magenta | NamedColor::DimMagenta => Some(5),
        NamedColor::Cyan | NamedColor::DimCyan => Some(6),
        NamedColor::White | NamedColor::DimWhite => Some(7),
        NamedColor::BrightBlack => Some(8),
        NamedColor::BrightRed => Some(9),
        NamedColor::BrightGreen => Some(10),
        NamedColor::BrightYellow => Some(11),
        NamedColor::BrightBlue => Some(12),
        NamedColor::BrightMagenta => Some(13),
        NamedColor::BrightCyan => Some(14),
        NamedColor::BrightWhite => Some(15),
        NamedColor::Foreground
        | NamedColor::Background
        | NamedColor::Cursor
        | NamedColor::BrightForeground
        | NamedColor::DimForeground => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "terminal-rust")]
    #[test]
    fn plain_history_replay_keeps_patches_tabs_and_link_boundaries() {
        use super::super::{TerminalEngineKind, TerminalScreen};

        let mut original = TerminalScreen::with_engine(TerminalEngineKind::Native, 3, 32, 100);
        // Replay initializes both screen buffers through mode 1049, which
        // saves the home cursor. Make that state explicit on both sides
        // before comparing the serialized bytes.
        original.process_bytes(b"\x1b7");
        for n in 0..50 {
            original.process_bytes(format!("log entry {n:03}\r\n").as_bytes());
        }
        // A shared base may start with a multibyte character, and the
        // edited column can replace a multibyte character with ASCII.
        let mut expected = String::new();
        for color in [31, 32] {
            for number in ["é", "1", "2", " ", "3"] {
                original
                    .process_bytes(format!("\x1b[{color}m✓ {number}\x1b[m done\r\n").as_bytes());
                expected.push_str(&format!("✓ {number} done\n"));
            }
        }
        // A shared wide base has different column and byte offsets.
        // Change both sides of a spacer and then switch bases.
        let wide = ["0東京a", "1東京b", "2京京é", "3東京d", "4上海e", "5上海f"];
        for line in wide {
            original.process_bytes(format!("{line}\r\n").as_bytes());
        }
        original.process_bytes(b"\x1b[8msecret\x1b[m\r\n\x1b[8msecRet\x1b[m\r\n");
        assert_eq!(
            original.export_text(50, 68),
            format!("{expected}{}\n      \n      ", wide.join("\n"))
        );
        // A unique ASCII line may have adjacent runs, an unstyled gap
        // and a final style that must end before the following row.
        let styled = original.total_text_lines() - 1;
        original.process_bytes(
            b"pre \x1b[31mred\x1b[34mblue\x1b[m gap \x1b[38;2;3;5;8mend\x1b[m\r\nplain\r\n",
        );
        // Byte offsets differ from columns on both sides of each
        // wide glyph. Change the color at the same run index too.
        original.process_bytes(
            "é\x1b[31m東🚀\x1b[34m🙂\x1b[m café\x1b[1m終\x1b[m\r\n\
             🐝\x1b[35m界\x1b[3mβ\x1b[m\r\n"
                .as_bytes(),
        );
        original
            .process_bytes(b"\x1b]8;;https://example.test/\x1b\\link\r\n\x1b]8;;\x1b\\plain\r\n");
        original.process_bytes(b"x\ty\r\n\r\n\x1b[34mblue\x1b[m\r\nend\r\n");
        original.process_bytes(
            "Zażółć\r\n東京 abc 漢字\r\n漢\t木\r\n\x1b[?2027h🇵🇱\r\n漢字\r\n🇺🇸\r\nend\r\n"
                .as_bytes(),
        );
        let bytes = original.export_replay_bytes();
        let mut restored = TerminalScreen::with_engine(TerminalEngineKind::Native, 3, 32, 100);
        restored.process_bytes(&bytes);
        assert_eq!(
            restored.text_lines(0, restored.total_text_lines()),
            original.text_lines(0, original.total_text_lines())
        );
        assert_eq!(restored.export_replay_bytes(), bytes);
        for first in [styled, styled + 2] {
            let offset = original.total_scrollback_rows() - first;
            original.set_scrollback(offset);
            restored.set_scrollback(offset);
            assert_eq!(
                restored.render_snapshot().color_lines,
                original.render_snapshot().color_lines
            );
        }
    }

    #[test]
    fn replay_keeps_maximum_length_truecolor_and_underline_parameters() {
        let color = CellColor::Rgb(255, 254, 253);
        let style = ReplayStyle {
            fg: color,
            bg: color,
            attrs: REPLAY_ATTRS,
            underline_color: Some(color),
        };
        let mut bytes = Vec::new();
        style.write_sgr(&mut bytes).unwrap();
        assert_eq!(
            bytes,
            b"\x1b[0;1;2;3;4:2;7;8;9;38;2;255;254;253;48;2;255;254;253;58;2;255;254;253m"
        );
    }

    /// The compact SGR table must match the one it replaced, entry by entry.
    #[test]
    fn named_color_sgr_matches_the_ansi_table() {
        let table = [
            (NamedColor::Black, 30),
            (NamedColor::Red, 31),
            (NamedColor::Green, 32),
            (NamedColor::Yellow, 33),
            (NamedColor::Blue, 34),
            (NamedColor::Magenta, 35),
            (NamedColor::Cyan, 36),
            (NamedColor::White, 37),
            (NamedColor::DimBlack, 30),
            (NamedColor::DimRed, 31),
            (NamedColor::DimGreen, 32),
            (NamedColor::DimYellow, 33),
            (NamedColor::DimBlue, 34),
            (NamedColor::DimMagenta, 35),
            (NamedColor::DimCyan, 36),
            (NamedColor::DimWhite, 37),
            (NamedColor::BrightBlack, 90),
            (NamedColor::BrightRed, 91),
            (NamedColor::BrightGreen, 92),
            (NamedColor::BrightYellow, 93),
            (NamedColor::BrightBlue, 94),
            (NamedColor::BrightMagenta, 95),
            (NamedColor::BrightCyan, 96),
            (NamedColor::BrightWhite, 97),
            (NamedColor::Cursor, 39),
        ];
        for (color, foreground) in table {
            assert_eq!(named_color_sgr(color, true), foreground, "{color:?}");
            assert_eq!(named_color_sgr(color, false), foreground + 10, "{color:?}");
        }
        for color in [
            NamedColor::Foreground,
            NamedColor::BrightForeground,
            NamedColor::DimForeground,
        ] {
            assert_eq!(named_color_sgr(color, true), 39);
            assert_eq!(named_color_sgr(color, false), 39);
        }
        assert_eq!(named_color_sgr(NamedColor::Background, true), 49);
        assert_eq!(named_color_sgr(NamedColor::Background, false), 49);
    }

    #[test]
    fn replay_resumes_dec_line_drawing_on_active_and_saved_cursors() {
        use super::super::{TerminalEngineKind, TerminalScreen};

        let engines = [
            #[cfg(feature = "terminal")]
            TerminalEngineKind::Alacritty,
            #[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
            TerminalEngineKind::Native,
            #[cfg(feature = "terminal-ghostty")]
            TerminalEngineKind::Ghostty,
        ];
        for source in engines {
            for (prefix, suffix, expected) in [
                ("MARK\x1b(0lq", "qk\x1b(B!", "MARK┌──┐!"),
                ("\x1b)0\x0elq", "qk\x0fq", "┌──┐q"),
                ("\x1b)0l", "\x0eqk", "l─┐"),
                ("\x1b(0l\x1b7\x1b(Bxyz", "\x1b8qk", "┌─┐z"),
                ("\x1b)0\x0el\x1b7\x1b)Bxyz", "\x1b8qk", "┌─┐z"),
                ("\x1b)0\x0el\x1b7\x0fxyz", "\x1b8qk", "┌─┐z"),
                ("\x1b(0l\x1b[?1049h\x1b[H\x1b(Bq\x1b)0\x0el", "qk", "q┌─┐"),
                ("\x1b[?1049h\x1b(0l\x1b7\x1b(Bxyz", "\x1b8qk", "┌─┐z"),
                ("\x1b(0l\x1b[?1049h\x1b(Bxyz", "\x1b[?1049lqk", "┌─┐"),
                ("\x1b)0\x0el\x1b[?1049h\x0fxyz", "\x1b[?1049lqk", "┌─┐"),
                ("\x1b(0l\x1b7\x1b(Bxyz\x1b8", "qk", "┌─┐z"),
                ("\x1b(0l\x1b7\x1bcq", "\x1b8k", "k"),
                ("\x1b(0l\x1b7\x1b(Bq\x1b7xy", "\x1b8k", "┌qky"),
            ] {
                let mut live = TerminalScreen::with_engine(source, 4, 20, 10);
                live.process_bytes(prefix.as_bytes());
                let replay = live.export_replay_bytes();
                live.process_bytes(suffix.as_bytes());
                assert_eq!(
                    live.text_lines(0, 1),
                    [expected],
                    "live {source:?} {prefix:?}"
                );
                for receiver in engines {
                    let mut restored = TerminalScreen::with_engine(receiver, 4, 20, 10);
                    for byte in &replay {
                        restored.process_bytes(std::slice::from_ref(byte));
                    }
                    restored.process_bytes(suffix.as_bytes());
                    assert_eq!(
                        restored.text_lines(0, 1),
                        [expected],
                        "{source:?} -> {receiver:?} {prefix:?}"
                    );
                }
            }
            // The first graphic after a filled margin must still wrap.
            let mut live = TerminalScreen::with_engine(source, 3, 2, 10);
            live.process_bytes(b"\x1b(0lq");
            let replay = live.export_replay_bytes();
            for receiver in engines {
                let mut restored = TerminalScreen::with_engine(receiver, 3, 2, 10);
                restored.process_bytes(&replay);
                restored.process_bytes(b"qk");
                assert_eq!(
                    restored.text_lines(0, 2),
                    ["┌─", "─┐"],
                    "{source:?} -> {receiver:?}"
                );
            }
        }
    }

    #[cfg(any(
        feature = "terminal-rust",
        not(feature = "terminal"),
        feature = "terminal-ghostty"
    ))]
    #[test]
    fn replay_keeps_primary_saved_graphics_when_mode_47_copies_the_cursor() {
        use super::super::{TerminalEngineKind, TerminalScreen};

        // These engines implement the screen switches that leave DECSC intact.
        for kind in [
            #[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
            TerminalEngineKind::Native,
            #[cfg(feature = "terminal-ghostty")]
            TerminalEngineKind::Ghostty,
        ] {
            let new = || TerminalScreen::with_engine(kind, 4, 20, 10);
            for mode in [47, 1047] {
                let mut live = new();
                live.process_bytes(
                    format!("\x1b)0\x0el\x1b7\x0fxyz\x1b[?{mode}h\x1b[Halt").as_bytes(),
                );
                let mut restored = new();
                let mut replay = Vec::new();
                assert!(live.write_viewport_replay_bytes(&mut replay).unwrap());
                restored.process_bytes(&replay);
                for screen in [&mut live, &mut restored] {
                    screen.process_bytes(format!("\x1b[?{mode}l\x1b8qk").as_bytes());
                    assert_eq!(screen.text_lines(0, 1), ["┌─┐z"], "{kind:?} {mode}");
                }
            }
        }
    }

    #[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
    #[test]
    fn replay_keeps_tab_revealed_by_overwriting_wrapped_wide_glyph() {
        use super::super::{TerminalEngineKind, TerminalScreen};

        // Seed 58815. HT annotates the last-column wrap padding. Its marker
        // becomes visible only after a narrow write replaces the wide glyph.
        let new = || TerminalScreen::with_engine(TerminalEngineKind::Native, 4, 9, 20);
        for erase in ["", "\x1b[K"] {
            let mut live = new();
            live.process_bytes("\t\x1b[44m中\x1b[m\x1b[?6l\t\t\x1b[2;1H".as_bytes());
            live.process_bytes(erase.as_bytes());
            let mut restored = new();
            restored.process_bytes(&live.export_replay_bytes());
            for screen in [&mut live, &mut restored] {
                let glyph = if erase.is_empty() { "中" } else { "" };
                assert_eq!(
                    screen.export_text(0, usize::MAX),
                    format!("\t       \n{glyph}\n\n")
                );
                screen.process_bytes(b"!");
                assert_eq!(screen.export_text(0, usize::MAX), "\t       \t\n!\n\n");
            }
            assert_eq!(
                live.render_snapshot().color_lines,
                restored.render_snapshot().color_lines
            );
        }
    }

    #[test]
    fn replay_keeps_tabs_reflowed_to_the_wrapped_margin() {
        use super::super::{TerminalEngineKind, TerminalScreen};

        // Ghostty stores spaces rather than HT markers.
        for kind in [
            #[cfg(feature = "terminal")]
            TerminalEngineKind::Alacritty,
            #[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
            TerminalEngineKind::Native,
        ] {
            // A tab originally points at a stop further right. Narrowing moves
            // the marker to the final column, sometimes in the history ring.
            for (start, input, rows, cols) in [
                (5, "\x1b[2;3H\t", 2, 3),
                (9, "ABC\t", 1, 4),
                (6, "\t", 1, 1),
                (6, "\x1b[44m\x1b[K\t\x1b[m", 5, 1),
            ] {
                let new = |rows, cols| TerminalScreen::with_engine(kind, rows, cols, 20);
                let mut original = new(4, start);
                original.process_bytes(input.as_bytes());
                original.resize(rows, cols);
                let text = |s: &TerminalScreen| s.text_lines(0, s.total_text_lines());
                let expected = text(&original);
                assert!(
                    expected.iter().any(|line| line.ends_with('\t')),
                    "{input:?}: {expected:?}"
                );
                let mut restored = new(rows, cols);
                for byte in original.export_replay_bytes() {
                    restored.process_bytes(&[byte]);
                }
                assert_eq!(text(&restored), expected, "{input:?}");
                let before = original.render_snapshot();
                let after = restored.render_snapshot();
                assert_eq!(after.wrapped_rows, before.wrapped_rows, "{input:?}");
                assert_eq!(after.color_lines, before.color_lines, "{input:?}");
                assert_eq!(
                    (after.cursor_row, after.cursor_col),
                    (before.cursor_row, before.cursor_col)
                );
                // A later DECRC must not revive the temporary pending wrap.
                restored.process_bytes(b"\x1b8Z");
                assert_eq!(restored.capture_frame().cell(0, 0).symbol, "Z");
            }
        }
    }

    #[cfg(all(feature = "terminal-ghostty", feature = "terminal-native"))]
    #[test]
    fn ghostty_replay_into_native_keeps_alternate_blanks_at_default_background() {
        use super::super::{TerminalEngineKind, TerminalScreen};

        let mut source = TerminalScreen::with_engine(TerminalEngineKind::Ghostty, 2, 6, 8);
        source.process_bytes(b"main\x1b[44m\x1b[?1049h\x1b[0m\x1b[2J\x1b[Halt");
        let mut restored = TerminalScreen::with_engine(TerminalEngineKind::Native, 2, 6, 8);
        restored.process_bytes(&source.export_replay_bytes());
        assert_eq!(restored.capture_frame().cells, source.capture_frame().cells);

        for screen in [&mut source, &mut restored] {
            screen.process_bytes(b"\x1b[?1049lX");
        }
        assert_eq!(restored.capture_frame().cells, source.capture_frame().cells);
        assert_eq!(restored.total_scrollback_rows(), 0);
    }

    #[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
    #[test]
    fn replay_preserves_default_blanks_after_colored_alternate_entry() {
        use super::super::{TerminalEngineKind, TerminalScreen};
        for mode in [47, 1049] {
            let new =
                |rows, cols| TerminalScreen::with_engine(TerminalEngineKind::Native, rows, cols, 8);
            let mut original = new(2, 4);
            original.process_bytes(format!("main\x1b[44m\x1b[?{mode}h").as_bytes());
            original.resize(3, 6);
            let mut restored = new(3, 6);
            restored.process_bytes(&original.export_replay_bytes());
            assert_eq!(
                restored.text_lines(0, 3),
                original.text_lines(0, 3),
                "mode {mode}"
            );
            assert_eq!(
                restored.render_snapshot().color_lines,
                original.render_snapshot().color_lines
            );
            for screen in [&mut original, &mut restored] {
                screen.process_bytes(format!("\x1b[?{mode}l\x1b[HX").as_bytes());
            }
            assert_eq!(
                restored.render_snapshot().color_lines,
                original.render_snapshot().color_lines
            );
            assert_eq!(
                restored.total_scrollback_rows(),
                original.total_scrollback_rows()
            );
        }
    }

    #[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
    #[test]
    fn replay_keeps_cluster_mode_across_independent_glyphs() {
        use super::super::{TerminalEngineKind, TerminalScreen};

        let new = || TerminalScreen::with_engine(TerminalEngineKind::Native, 3, 40, 4);
        let mut original = new();
        original.process_bytes("\x1b[?2027h👩🏿‍🦯 😀 👨🏽‍🍳".as_bytes());
        let bytes = original.export_replay_bytes();
        assert!(!bytes.windows(8).any(|s| s == b"\x1b[?2027l"));

        // A wide cell's spacer must not stand in for its base. Otherwise
        // the trailing ZWJ joins the next emoji across a scalar-mode edit.
        original.process_bytes(" 👩🏿‍\x1b[?2027l😀".as_bytes());
        let mut restored = new();
        restored.process_bytes(&original.export_replay_bytes());
        for screen in [&mut original, &mut restored] {
            screen.process_bytes("!🇯🇵".as_bytes());
        }
        let before = original.render_snapshot();
        let after = restored.render_snapshot();
        assert_eq!(before.color_lines, after.color_lines);
        assert_eq!(before.cursor_col, after.cursor_col);

        // A shorter screen archives the first three rows. Compare the
        // actual wire through the final marker with the same cells live.
        let repaint = |height| {
            let mut s = TerminalScreen::with_engine(TerminalEngineKind::Native, height, 40, 8);
            s.process_bytes(
                concat!(
                    "\x1b[?2027h👩🏿‍🦯 😀 👨🏽‍🍳\r\n",
                    "🇵🇱文e\u{301}👩🏽‍🚀\r\n",
                    "🧑‍🚀 👩🏿‍\x1b[?2027l😀\r\n",
                    "END"
                )
                .as_bytes(),
            );
            let mut bytes = s.export_replay_bytes();
            bytes.truncate(bytes.windows(3).position(|w| w == b"END").unwrap());
            bytes
        };
        assert_eq!(repaint(1), repaint(4));
    }

    #[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
    #[test]
    fn regional_indicators_join_after_growing_a_nonwrapping_alternate_screen() {
        use super::super::{TerminalEngineKind, TerminalScreen};

        let new = |cols| TerminalScreen::with_engine(TerminalEngineKind::Native, 1, cols, 20);
        let mut original = new(2);
        original.process_bytes(b"\x1b[?1049h\x1b[?7lab\x1b[?2027h");
        original.resize(1, 5);
        original.process_bytes("🇯🇵".as_bytes());
        let mut restored = new(5);
        restored.process_bytes(&original.export_replay_bytes());
        for screen in [&mut original, &mut restored] {
            assert_eq!(screen.text_lines(0, 1), ["a🇯🇵"]);
            screen.process_bytes(b"!");
            assert_eq!(screen.text_lines(0, 1), ["a🇯🇵!"]);
            assert_eq!(screen.render_snapshot().cursor_col, 4);
        }
    }

    #[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
    #[test]
    fn replay_keeps_separate_clusters_across_a_soft_wrap() {
        use super::super::{TerminalEngineKind, TerminalScreen};

        let new =
            |rows, cols| TerminalScreen::with_engine(TerminalEngineKind::Native, rows, cols, 20);
        let mut original = new(4, 8);
        original.process_bytes("\x1b[?2027h👩\u{200d}ab\x1b[1G".as_bytes());
        original.resize(1, 2);
        original.process_bytes("❤️".as_bytes());
        let mut restored = new(1, 2);
        restored.process_bytes(&original.export_replay_bytes());
        assert_eq!(restored.text_lines(0, 2), ["👩\u{200d}", "❤️"]);
        assert_eq!(original.text_lines(0, 2), restored.text_lines(0, 2));
        assert_eq!(
            original.render_snapshot().color_lines,
            restored.render_snapshot().color_lines
        );

        // Widening now places both clusters on the same line. A second
        // replay must preserve the break even without a physical wrap.
        original.resize(5, 6);
        original.process_bytes(b"01234");
        let mut wider = new(5, 6);
        wider.process_bytes(&original.export_replay_bytes());
        assert_eq!(original.text_lines(0, 5), wider.text_lines(0, 5));
        assert_eq!(
            original.render_snapshot().color_lines,
            wider.render_snapshot().color_lines
        );
    }

    #[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
    #[test]
    fn replay_preserves_a_bottom_row_wrapped_below_the_scroll_region() {
        use super::super::{TerminalEngineKind, TerminalScreen};

        let new = || TerminalScreen::with_engine(TerminalEngineKind::Native, 4, 3, 5);
        let mut original = new();
        original.process_bytes(b"\x1b[2;3r\x1b[4;1Habc ");
        let mut restored = new();
        restored.process_bytes(&original.export_replay_bytes());
        for screen in [&mut original, &mut restored] {
            assert!(screen.render_snapshot().wrapped_rows[3]);
            screen.process_bytes(b"X");
            assert_eq!(screen.text_lines(3, 4), [" Xc"]);
        }

        // Two consecutive soft wraps, the second below the margins.
        for (prefix, last) in [("abcde", "fg"), ("ab中d", "fg"), ("ab中d", "f界")] {
            let mut s = new();
            s.process_bytes(format!("\x1b[3;1H{prefix}\x1b[2;3r\x1b[4;3H{last}").as_bytes());
            let mut replay = new();
            replay.process_bytes(&s.export_replay_bytes());
            assert_eq!(&s.render_snapshot().wrapped_rows[2..], &[true, true]);
            assert_eq!(s.capture_frame(), replay.capture_frame());
            s.resize(4, 6);
            replay.resize(4, 6);
            assert_eq!(s.text_lines(0, 4), replay.text_lines(0, 4));
        }
    }

    #[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
    #[test]
    fn native_replay_keeps_the_next_print_in_its_original_cell() {
        use super::super::{TerminalEngineKind, TerminalScreen};

        let new = || TerminalScreen::with_engine(TerminalEngineKind::Native, 4, 4, 20);
        for (setup, next) in [
            ("abcd", "!"),
            ("ab中", "!"),
            ("\x1b[44mabcé\u{301}\x1b[31m", "!"),
            ("\x1b[?2027hab🇵🇱", "!"),
            ("abcd\x1b[Z", "!"),
            ("abcd\x1b[1K", "!"),
            ("\x1b[2;3r\x1b[3;1Habcd", "!"),
            ("\x1b[2;3r\x1b[?6h\x1b[2;1Habcd", "!"),
            ("abc\r\x1b[4h", "!"),
            ("\x1b[31mabc\x1b7\x1b[0m\x1b[3;2H", "\x1b8!"),
            ("ab中\x1b7\x1b[3;2H", "\x1b8!"),
            ("abcd\x1b[?1049h\x1b[H0123", "\x1b[?1049l!"),
            ("abcd\x1b[?1049h\x1b[H0123", "!"),
            (
                "\x1b[2;3H\x1b[1m\x1b7\x1b[0m\x1b[4;2H\x1b[?47hx",
                "\x1b[?47l\x1b8!",
            ),
            ("\x1b[2;3H\x1b7\x1b[4;2H\x1b[?47hx", "\x1b[?1049l!"),
        ] {
            let mut original = new();
            original.process_bytes(setup.as_bytes());
            let mut restored = new();
            for byte in original.export_replay_bytes() {
                restored.process_bytes(&[byte]);
            }
            for input in ["", next] {
                for screen in [&mut original, &mut restored] {
                    screen.process_bytes(input.as_bytes());
                }
                let before = original.render_snapshot();
                let after = restored.render_snapshot();
                assert_eq!(after.color_lines, before.color_lines, "{setup:?} {input:?}");
                assert_eq!(
                    after.wrapped_rows, before.wrapped_rows,
                    "{setup:?} {input:?}"
                );
                assert_eq!(
                    (after.cursor_row, after.cursor_col),
                    (before.cursor_row, before.cursor_col),
                    "{setup:?} {input:?}"
                );
                assert_eq!(
                    restored.text_lines(0, restored.total_text_lines()),
                    original.text_lines(0, original.total_text_lines()),
                    "{setup:?} {input:?}"
                );
            }
        }
    }

    /// Receivers without modes 47 and 1047 must still switch screens, so
    /// the alternate repaint never lands on the primary screen.
    #[cfg(feature = "terminal-native")]
    #[test]
    fn native_alternate_replay_keeps_the_primary_screen_on_every_receiver() {
        use super::super::{TerminalEngineKind, TerminalScreen};

        let receivers = [
            TerminalEngineKind::Native,
            TerminalEngineKind::Alacritty,
            #[cfg(feature = "terminal-ghostty")]
            TerminalEngineKind::Ghostty,
        ];
        for (enter, exit) in [("47", "1049"), ("1047", "1049"), ("1049", "1049")] {
            let mut source = TerminalScreen::with_engine(TerminalEngineKind::Native, 4, 12, 10);
            source.process_bytes(format!("primary\x1b[?{enter}h\x1b[2;3Halt").as_bytes());
            let replay = source.export_replay_bytes();
            for kind in receivers {
                let mut restored = TerminalScreen::with_engine(kind, 4, 12, 10);
                restored.process_bytes(&replay);
                assert_eq!(
                    restored.text_lines(0, 4),
                    ["", "  alt", "", ""],
                    "{kind:?} {enter}"
                );
                restored.process_bytes(format!("\x1b[?{exit}l").as_bytes());
                assert_eq!(restored.text_lines(0, 1), ["primary"], "{kind:?} {enter}");
            }
        }
        // Mode 47 keeps the primary saved cursor for a later DECRC.
        let mut original = TerminalScreen::with_engine(TerminalEngineKind::Native, 4, 12, 10);
        original.process_bytes(b"\x1b[2;3H\x1b7\x1b[4;1H\x1b[?47hx");
        let mut restored = TerminalScreen::with_engine(TerminalEngineKind::Native, 4, 12, 10);
        restored.process_bytes(&original.export_replay_bytes());
        for screen in [&mut original, &mut restored] {
            screen.process_bytes(b"\x1b[?47l\x1b8!");
        }
        let (before, after) = (original.render_snapshot(), restored.render_snapshot());
        assert_eq!(
            (after.cursor_row, after.cursor_col),
            (before.cursor_row, before.cursor_col)
        );
        assert_eq!(restored.text_lines(0, 4), original.text_lines(0, 4));
    }

    #[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
    #[test]
    fn replay_restores_a_saved_pending_advance_without_detaching_the_wrap() {
        use super::super::{TerminalEngineKind, TerminalScreen};

        let new = || TerminalScreen::with_engine(TerminalEngineKind::Native, 3, 4, 10);
        let mut original = new();
        original.process_bytes(b"abcd\x1b7ef");
        let mut restored = new();
        restored.process_bytes(&original.export_replay_bytes());
        assert!(restored.render_snapshot().wrapped_rows[0]);
        let mut widened = new();
        widened.process_bytes(&original.export_replay_bytes());
        for screen in [&mut original, &mut widened] {
            screen.resize(3, 8);
        }
        assert_eq!(widened.text_lines(0, 3), ["abcdef", "", ""]);
        assert_eq!(widened.text_lines(0, 3), original.text_lines(0, 3));
        // The saved advance still wraps the next print after DECRC.
        restored.process_bytes(b"\x1b8X");
        assert_eq!(restored.text_lines(0, 2), ["abcd", "Xf"]);
    }

    #[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
    #[test]
    fn native_replay_keeps_the_saved_cursor_across_later_resizes() {
        use super::super::{TerminalEngineKind, TerminalScreen};

        for (setup, next) in [
            ("\x1b[2;15H\x1b7\x1b[H", "\x1b8!"),
            ("\x1b[2;1Habcdefghijklmn\x1b[?1049h", "\x1b[?1049l\x1b8!"),
        ] {
            let mut original = TerminalScreen::with_engine(TerminalEngineKind::Native, 4, 20, 20);
            original.process_bytes(setup.as_bytes());
            original.resize(4, 10);
            let mut restored = TerminalScreen::with_engine(TerminalEngineKind::Native, 4, 10, 20);
            restored.process_bytes(&original.export_replay_bytes());
            for screen in [&mut original, &mut restored] {
                screen.resize(4, 20);
                screen.process_bytes(next.as_bytes());
            }
            let (before, after) = (original.render_snapshot(), restored.render_snapshot());
            assert_eq!(
                (after.cursor_row, after.cursor_col),
                (before.cursor_row, before.cursor_col),
                "{setup:?}"
            );
            assert_eq!(
                restored.text_lines(0, restored.total_text_lines()),
                original.text_lines(0, original.total_text_lines()),
                "{setup:?}"
            );
        }
    }

    #[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
    #[test]
    fn native_replay_keeps_custom_backtab_and_one_row_width_clusters() {
        use super::super::{TerminalEngineKind, TerminalScreen};

        let cases: &[((u16, u16), &str, &[&str])] = &[
            // Custom backtab targets (live, cleared defaults, DECSC, hidden primary, cleared stop).
            ((2, 4), "\x1b[3G\x1bH\x1b[1Gabcd\x1b[Z", &["!", "\r\t!"]),
            (
                (2, 10),
                "\x1b[3g\x1b[4G\x1bH\x1b[1G0123456789\x1b[Z",
                &["!", "\r\t!", "\x1b[Z!"],
            ),
            (
                (2, 12),
                "\x1b[3g\x1b[5G\x1bH\x1b[9G\x1bH\x1b[1G0123456789ab\x1b[Z",
                &["\x1b[Z\x1b[D!"],
            ),
            (
                (2, 4),
                "\x1b[3G\x1bH\x1b[1Gabcd\x1b[Z\x1b7\x1b[2;1H",
                &["\x1b8!"],
            ),
            (
                (2, 4),
                "\x1b[3G\x1bH\x1b[1Gabcd\x1b[Z\x1b[0g",
                &["!", "\r\t!"],
            ),
            (
                (2, 4),
                "\x1b[3G\x1bH\x1b[1Gabcd\x1b[Z\x1b[?1049h",
                &["\x1b[?1049l!"],
            ),
            // One-row grids ending in width-changing or wide grapheme clusters.
            ((1, 4), "\x1b[?2027hab🇵🇱", &["!"]),
            ((1, 4), "\x1b[?2027hab❤\u{fe0f}", &["!"]),
            ((1, 4), "\x1b[?2027hab👍🏽", &["!"]),
            ((1, 4), "\x1b[?2027hab👨‍👩‍👧", &["!"]),
            ((1, 4), "\x1b[?2027habc\x1b[?7l⌚\u{fe0e}\x1b[?7h", &["!"]),
            ((1, 1), "\x1b[?2027h⚡\u{fe0e}", &["!"]),
            // Combined one-row wide cluster + custom backtab / DECSC / DECOM.
            (
                (1, 4),
                "\x1b[?2027h\x1b[2G\x1bH\x1b[1Gab🇵🇱\x1b[Z",
                &["!", "\r\t!"],
            ),
            ((1, 4), "\x1b[?2027hab🇵🇱\x1b7\x1b[1;1Hx", &["\x1b8!"]),
            ((1, 4), "\x1b[?2027hx\x1b7y🇵🇱", &["!", "\x1b8!"]),
            ((1, 4), "\x1b[?6h\x1b[?2027hab🇵🇱", &["!"]),
            // Multi-row grid where every row ends in a width-changing cluster.
            ((2, 4), "\x1b[?2027hab🇵🇱\r\ncd👍🏽", &["!"]),
        ];

        for &((rows, cols), setup, futures) in cases {
            for &next in futures {
                let mut original =
                    TerminalScreen::with_engine(TerminalEngineKind::Native, rows, cols, 20);
                original.process_bytes(setup.as_bytes());
                let mut restored =
                    TerminalScreen::with_engine(TerminalEngineKind::Native, rows, cols, 20);
                for byte in original.export_replay_bytes() {
                    restored.process_bytes(&[byte]);
                }
                for input in ["", next] {
                    for screen in [&mut original, &mut restored] {
                        screen.process_bytes(input.as_bytes());
                    }
                    let before = original.render_snapshot();
                    let after = restored.render_snapshot();
                    assert_eq!(after.color_lines, before.color_lines, "{setup:?} {input:?}");
                    assert_eq!(
                        after.wrapped_rows, before.wrapped_rows,
                        "{setup:?} {input:?}"
                    );
                    assert_eq!(
                        (after.cursor_row, after.cursor_col),
                        (before.cursor_row, before.cursor_col),
                        "{setup:?} {input:?}"
                    );
                    assert_eq!(
                        restored.text_lines(0, restored.total_text_lines()),
                        original.text_lines(0, original.total_text_lines()),
                        "{setup:?} {input:?}"
                    );
                }
            }
        }
    }

    #[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
    #[test]
    fn native_replay_custom_tabs_and_clusters_interoperate_across_engines() {
        use super::super::engine::ENGINES;
        use super::super::{TerminalEngineKind, TerminalScreen};

        for &((rows, cols), setup, next) in &[
            ((2, 4), "\x1b[3G\x1bH\x1b[1Gabcd\x1b[Z", "!"),
            ((2, 4), "\x1b[3G\x1bH\x1b[1Gabcd\x1b[Z", "\r\t!"),
            ((2, 4), "\x1b[3G\x1bH\x1b[1Gabcd\x1b[Z\x1b[0g", "!"),
            ((1, 4), "\x1b[?2027hab🇵🇱", "!"),
            ((1, 4), "\x1b[?2027hab❤\u{fe0f}", "!"),
        ] {
            let mut native =
                TerminalScreen::with_engine(TerminalEngineKind::Native, rows, cols, 20);
            native.process_bytes(setup.as_bytes());
            let replay = native.export_replay_bytes();

            for &kind in ENGINES {
                let mut direct = TerminalScreen::with_engine(kind, rows, cols, 20);
                direct.process_bytes(setup.as_bytes());
                let mut from_replay = TerminalScreen::with_engine(kind, rows, cols, 20);
                from_replay.process_bytes(&replay);

                for input in ["", next] {
                    for screen in [&mut direct, &mut from_replay] {
                        screen.process_bytes(input.as_bytes());
                    }
                    let expected = direct.render_snapshot();
                    let actual = from_replay.render_snapshot();
                    assert_eq!(actual.text, expected.text, "{kind:?} {setup:?} {input:?}");
                    assert_eq!(
                        (actual.cursor_row, actual.cursor_col),
                        (expected.cursor_row, expected.cursor_col),
                        "{kind:?} {setup:?} {input:?}"
                    );
                }
            }
        }
    }

    #[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
    #[test]
    fn native_replay_restores_pending_advance_without_overwriting_tabs_or_padding() {
        use super::super::{TerminalEngineKind, TerminalScreen};

        // 1-row grid ending in HT with pending advance restored via DECRC.
        let mut ht = TerminalScreen::with_engine(TerminalEngineKind::Native, 1, 4, 8);
        ht.process_bytes(b"abc \x1b7\x1b[C\t\x1b8");
        let mut ht_restored = TerminalScreen::with_engine(TerminalEngineKind::Native, 1, 4, 8);
        ht_restored.process_bytes(&ht.export_replay_bytes());
        assert_eq!(ht_restored.text_lines(0, 1), ht.text_lines(0, 1));
        assert_eq!(
            ht_restored.render_snapshot().color_lines,
            ht.render_snapshot().color_lines
        );

        for s in [&mut ht, &mut ht_restored] {
            s.process_bytes(b"X");
            assert_eq!(s.text_lines(0, 2), ["abc\t", "X"]);
        }

        // 2-col 1-row grid starting with a widened narrow base after a leading wide spacer.
        let mut spacer = TerminalScreen::with_engine(TerminalEngineKind::Native, 1, 2, 8);
        spacer.process_bytes("\x1b[?2027ha❤\u{fe0f}".as_bytes());
        let mut spacer_restored = TerminalScreen::with_engine(TerminalEngineKind::Native, 1, 2, 8);
        spacer_restored.process_bytes(&spacer.export_replay_bytes());
        assert_eq!(
            spacer_restored.text_lines(0, spacer_restored.total_text_lines()),
            spacer.text_lines(0, spacer.total_text_lines())
        );
        for s in [&mut spacer, &mut spacer_restored] {
            s.process_bytes(b"X");
            assert_eq!(s.text_lines(0, 3), ["a", "❤\u{fe0f}", "X"]);
        }
        spacer.resize(1, 4);
        spacer_restored.resize(1, 4);
        assert_eq!(
            spacer_restored.text_lines(0, spacer_restored.total_text_lines()),
            spacer.text_lines(0, spacer.total_text_lines())
        );
    }

    #[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
    #[test]
    fn cursor_report_restore_requires_a_complete_supported_record() {
        use super::super::{TerminalEngineKind, TerminalScreen};

        let new = || TerminalScreen::with_engine(TerminalEngineKind::Native, 4, 4, 8);
        let valid = b"\x1bP1$t1;4;1;@;@;I;0;2;@;BBBB\x1b\\";
        for cut in 0..=valid.len() {
            let mut s = new();
            s.process_bytes(b"\x1b[2;4r");
            s.process_bytes(&valid[..cut]);
            s.process_bytes(&valid[cut..]);
            s.process_bytes(b"X");
            assert_eq!(s.text_lines(0, 4), ["", "    ", "X", ""]);
            assert!(s.drain_responses().is_empty());
        }
        for bad in [
            "1$t1;4;1;@;@;H;0;2;@;BBBB\x18",
            "1$t2;4;1;@;@;H;0;2;@;BBBB\x1a",
            "1;2$t1;4;1;@;@;H;0;2;@;BBBB",
            "1$t1;4;1;@;@;Z;0;2;@;BBBB",
            "1$t+1;4;1;@;@;H;0;2;@;BBBB",
            "1$t1;0;1;@;@;H;0;2;@;BBBB",
            "1$t00000000000001;4;1;@;@;H;0;2;@;BBBB",
        ] {
            let mut s = new();
            s.process_bytes(format!("a\x1bP{bad}\x1b\\X").as_bytes());
            assert_eq!(s.text_lines(0, 1), ["aX"], "{bad:?}");
        }
    }

    #[test]
    fn replay_carries_a_split_utf8_character_into_the_next_read() {
        use super::super::{TerminalScreen, engine::ENGINES};

        for &kind in ENGINES {
            for glyph in ["ł", "中", "🦀"] {
                for split in 1..glyph.len() {
                    let mut source = TerminalScreen::with_engine(kind, 3, 16, 8);
                    source.process_bytes(b"job ");
                    for byte in glyph.as_bytes()[..split].chunks(1) {
                        source.process_bytes(byte);
                    }
                    let mut replay = Vec::new();
                    assert!(source.write_viewport_replay_bytes(&mut replay).unwrap());
                    assert_eq!(source.export_replay_bytes(), replay);
                    let rest = [&glyph.as_bytes()[split..], " é".as_bytes()].concat();
                    for &target in ENGINES {
                        let mut copy = TerminalScreen::with_engine(target, 3, 16, 8);
                        copy.process_bytes(&replay);
                        copy.process_bytes(&rest);
                        assert_eq!(
                            copy.export_text(0, 3).trim_end(),
                            format!("job {glyph} é"),
                            "{kind:?} to {target:?} at {split}"
                        );
                    }
                    source.reset();
                    assert!(
                        !source
                            .export_replay_bytes()
                            .ends_with(&glyph.as_bytes()[..split])
                    );
                }
            }
        }
    }

    #[test]
    fn replay_resumes_split_controls_without_repeating_events() {
        use super::super::{TerminalScreen, engine::ENGINES};

        for &kind in ENGINES {
            let input = b"M\x1b[2;3H\x1b(0lqk";
            for cut in 1..input.len() {
                let mut source = TerminalScreen::with_engine(kind, 3, 10, 8);
                for byte in input[..cut].chunks(1) {
                    source.process_bytes(byte);
                }
                assert!(!source.replay_pending());
                let replay = source.export_replay_bytes();
                for &receiver in ENGINES {
                    let mut copy = TerminalScreen::with_engine(receiver, 3, 10, 8);
                    copy.process_bytes(&replay);
                    copy.process_bytes(&input[cut..]);
                    assert_eq!(
                        copy.text_lines(0, 2),
                        ["M", "  ┌─┐"],
                        "{kind:?} to {receiver:?} at {cut}"
                    );
                }
            }

            let mut source = TerminalScreen::with_engine(kind, 3, 10, 8);
            source.process_bytes(b"\x1b[1\x07;");
            assert!(source.export_replay_bytes().ends_with(b"\x1b[1;"));
            source.process_bytes(&[b'2'; 40]);
            assert!(source.replay_pending());
            source.process_bytes(b"m");
            assert!(!source.replay_pending());
            for prefix in [b"\x1b]52;c;".as_slice(), b"\x1bPq", b"\x1b_"] {
                source.process_bytes(prefix);
                source.process_bytes(b"hidden");
                assert!(source.replay_pending());
                assert!(
                    !source
                        .export_replay_bytes()
                        .windows(6)
                        .any(|s| s == b"hidden")
                );
                source.process_bytes(b"\x1b\\");
                assert!(!source.replay_pending());
            }
        }
    }

    #[test]
    fn timed_out_synchronized_update_can_seed_a_client_mid_sequence() {
        use super::super::{TerminalScreen, engine::ENGINES};

        for &kind in ENGINES {
            let mut source = TerminalScreen::with_engine(kind, 3, 12, 8);
            source.process_bytes(b"\x1b[?2026hHELLO\x1b[2;");
            assert!(source.replay_pending());
            source.commit_synchronized_update();
            assert!(!source.replay_pending(), "{kind:?}");
            let replay = source.export_replay_bytes();
            assert_eq!(source.commit_synchronized_update(), Default::default());
            for &receiver in ENGINES {
                let mut copy = TerminalScreen::with_engine(receiver, 3, 12, 8);
                copy.process_bytes(&replay);
                copy.process_bytes(b"3Hworld\x1b[?2026l!");
                assert_eq!(
                    copy.text_lines(0, 2),
                    ["HELLO", "  world!"],
                    "{kind:?} to {receiver:?}"
                );
            }
            source.process_bytes(b"3Hworld\x1b[?2026l!");
            assert_eq!(source.text_lines(0, 2), ["HELLO", "  world!"]);
        }
    }

    #[test]
    fn replay_after_synchronized_update_preserves_editing_modes() {
        use super::super::{TerminalScreen, engine::ENGINES};

        for &kind in ENGINES {
            let mut source = TerminalScreen::with_engine(kind, 3, 10, 8);
            source.process_bytes(b"\x1b[?2026habcd\r");
            assert!(source.synchronized_update_pending(), "{kind:?}");
            source.process_bytes(b"\x1b[4h\x1b[20h\x1b[?2026l");
            assert!(!source.synchronized_update_pending(), "{kind:?}");
            let replay = source.export_replay_bytes();
            for &target in ENGINES {
                let mut copy = TerminalScreen::with_engine(target, 3, 10, 8);
                copy.process_bytes(&replay);
                copy.process_bytes(b"x\nY");
                // Compare LF with the receiver's own live semantics.
                // Some engines report LNM but only apply it to NEL.
                let mut live = TerminalScreen::with_engine(target, 3, 10, 8);
                live.process_bytes(b"abcd\r\x1b[4h\x1b[20hx\nY");
                let text = copy.export_text(0, 3);
                assert!(
                    text.starts_with("xabcd\n"),
                    "{kind:?} to {target:?}: {text:?}"
                );
                assert_eq!(text, live.export_text(0, 3), "{kind:?} to {target:?}");
            }
        }
    }

    #[test]
    fn replay_preserves_styled_trailing_blanks_across_engines() {
        use super::super::TerminalScreen;
        use super::super::engine::ENGINES;

        let cases: &[(&str, &[u8])] = &[
            ("bold", b"ok\x1b[1m \x1b[0m   \r\n"),
            ("dim", b"ok\x1b[2m \x1b[0m   \r\n"),
            ("italic", b"ok\x1b[3m \x1b[0m   \r\n"),
            ("hidden", b"ok\x1b[8m \x1b[0m   \r\n"),
            ("underline_color", b"ok\x1b[58;2;255;0;0m \x1b[0m   \r\n"),
            ("last_col_bold", b"1234567\x1b[1m \x1b[0m\r\nnext"),
            ("wrapped_then_bold", b"12345678\x1b[1m \x1b[0m   \r\n"),
            (
                "linked_bold_space",
                b"ok\x1b]8;;https://example.test/\x1b\\\x1b[1m \x1b[0m\x1b]8;;\x1b\\  \r\n",
            ),
            (
                "alt_screen_bold",
                b"main\x1b[1m \x1b[0m\x1b[?1049halt\x1b[1m \x1b[0m   \r\n",
            ),
            (
                "history_and_live",
                b"h0\x1b[1m \x1b[0m  \r\nh1\x1b[3m \x1b[0m  \r\nplain\r\nv0\x1b[2m \x1b[0m  \r\nv1\x1b[8m \x1b[0m",
            ),
        ];

        for &kind in ENGINES {
            for &(name, input) in cases {
                let mut original = TerminalScreen::with_engine(kind, 3, 8, 16);
                original.process_bytes(input);
                let bytes = original.export_replay_bytes();
                let mut restored = TerminalScreen::with_engine(kind, 3, 8, 16);
                restored.process_bytes(&bytes);

                let before = original.render_snapshot();
                let after = restored.render_snapshot();
                assert_eq!(after.text, before.text, "{kind:?} {name}");
                assert_eq!(after.color_lines, before.color_lines, "{kind:?} {name}");
                assert_eq!(after.underlines, before.underlines, "{kind:?} {name}");
                assert_eq!(after.hyperlinks, before.hyperlinks, "{kind:?} {name}");
                assert_eq!(after.wrapped_rows, before.wrapped_rows, "{kind:?} {name}");
                assert_eq!(
                    (after.cursor_row, after.cursor_col),
                    (before.cursor_row, before.cursor_col),
                    "{kind:?} {name}"
                );
                let frame = restored.capture_frame();
                assert_eq!(frame, original.capture_frame(), "{kind:?} {name}");
                match name {
                    "bold" => {
                        assert!(frame.cell(2, 0).modifiers.bold, "{kind:?} bold cell");
                        assert!(!frame.cell(3, 0).modifiers.bold, "{kind:?} plain tail");
                    }
                    "dim" => assert!(frame.cell(2, 0).modifiers.dim, "{kind:?} dim cell"),
                    "italic" => assert!(frame.cell(2, 0).modifiers.italic, "{kind:?} italic cell"),
                    "hidden" => assert!(frame.cell(2, 0).modifiers.hidden, "{kind:?} hidden cell"),
                    "underline_color" => assert_eq!(
                        frame.cell(2, 0).underline_color,
                        crate::style::Color::Rgb(255, 0, 0),
                        "{kind:?} underline_color cell"
                    ),
                    _ => {}
                }
                assert_eq!(
                    restored.text_lines(0, restored.total_text_lines()),
                    original.text_lines(0, original.total_text_lines()),
                    "{kind:?} {name}"
                );

                let history = original.total_scrollback_rows();
                assert_eq!(
                    restored.total_scrollback_rows(),
                    history,
                    "{kind:?} {name} history"
                );
                if history > 0 {
                    original.set_scrollback(history);
                    restored.set_scrollback(history);
                    assert_eq!(
                        restored.render_snapshot().color_lines,
                        original.render_snapshot().color_lines,
                        "{kind:?} {name} scrollback colors"
                    );
                    assert_eq!(
                        restored.capture_frame(),
                        original.capture_frame(),
                        "{kind:?} {name} scrollback frame"
                    );
                }
                if name == "alt_screen_bold" {
                    for screen in [&mut original, &mut restored] {
                        screen.process_bytes(b"\x1b[?1049l");
                    }
                    let primary = restored.capture_frame();
                    assert_eq!(
                        primary,
                        original.capture_frame(),
                        "{kind:?} {name} primary frame"
                    );
                    assert!(
                        primary.cell(4, 0).modifiers.bold,
                        "{kind:?} primary bold cell"
                    );
                }
            }

            // Plain trailing blanks remain trimmed.
            let mut trimmed = TerminalScreen::with_engine(kind, 3, 8, 16);
            trimmed.process_bytes(b"ok\r\n");
            let mut spaced = TerminalScreen::with_engine(kind, 3, 8, 16);
            spaced.process_bytes(b"ok   \r\n");
            assert_eq!(
                spaced.export_replay_bytes(),
                trimmed.export_replay_bytes(),
                "{kind:?} plain trailing spaces"
            );
        }
    }
}
