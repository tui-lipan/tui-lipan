//! Replay streams: terminal state written back out as VT bytes, for any engine.

use std::io::{self, Write};
use unicode_width::UnicodeWidthChar;

use super::engine::{
    CellAttrs, CellColor, CellRead, Charsets, CursorTemplate, LinkRead, ModeFlags, NamedColor,
    RowRead, TerminalEngine,
};

/// Write the active screen of `engine` as a repaint: text, styles and hyperlinks.
///
/// `include_scrollback` starts from the oldest history line instead of the top of the live
/// screen. `before_line` runs before each row with the row's index in the written range and
/// whether the previous row ended in a soft wrap.
///
/// RIS already blanks the primary grid. Avoid ED 2 there because Alacritty
/// would scroll the cleared viewport into history, adding a phantom row.
pub fn write_grid_repaint<E: TerminalEngine, W: Write>(
    engine: &E,
    writer: &mut W,
    include_scrollback: bool,
    mut before_line: impl FnMut(&mut W, usize, bool) -> io::Result<()>,
) -> io::Result<()> {
    let history = engine.history_size();
    let start = if include_scrollback { 0 } else { history };
    let end = history + engine.screen_lines();
    writer.write_all(b"\x1b[0m\x1b[H")?;
    if include_scrollback || !engine.modes().contains(ModeFlags::ALT_SCREEN) {
        // Tab stops belong to the terminal, including viewport-only replay.
        write_tabs(engine, writer)?;
    } else {
        // Switching screens can copy the primary pen. SGR 0 does not close OSC 8.
        write_replay_hyperlink::<_, E::Link>(writer, None)?;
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
        let erased_wrap =
            pending_padding && commit_edited_wrap(writer, cells, &mut style, hyperlink.as_ref())?;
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
                finish_cluster = ends_open_cluster(cells);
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
        for (col, row) in (0..end_col)
            .map(|col| (col, cells))
            .chain((rewrap > 0).then_some((0, &cells[..rewrap])))
        {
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
            used_saved_cursor |= write_row_cell(
                writer,
                row,
                col,
                clustered == Some(true),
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
        let erased_wrap =
            pending_padding && commit_edited_wrap(writer, cells, &mut style, hyperlink.as_ref())?;
        pending_padding = false;
        if wrapline {
            finish_cluster = ends_open_cluster(cells);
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
                cells,
                col,
                clustered == Some(true),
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
pub fn write_cursor<E: TerminalEngine, W: Write>(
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
    if engine.alt_keeps_saved() && engine.saved_cursor().is_none() {
        // The compatibility 1049 after mode 47 saved a copy of the
        // primary cursor. An untouched alternate DECRC must go home.
        writer.write_all(b"\x1b[H\x1b7")?;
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
    // Redrawing this indicator would join it to the previous one.
    if modes.is_some() && wide_indicator(cell) && follows_indicator(cells, start) {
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

pub fn write_protection(writer: &mut impl Write, protected: bool) -> io::Result<()> {
    writer.write_all(if protected {
        b"\x1b[1\"q"
    } else {
        b"\x1b[0\"q"
    })
}

// Distinct log lines often have identical style sequences. Reuse the
// escape at each run position for this repaint only, checking the full
// pen on every hit. No references into history survive a repaint.
#[derive(Default)]
pub(super) struct SgrCache(Vec<(ReplayStyle, String)>);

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

pub fn write_dec_mode<W: Write>(writer: &mut W, mode: u16, enabled: bool) -> io::Result<()> {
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

// A later edit can replace the glyph that produced the previous
// row's padding. Recreate that wrap using the padding's original pen
// and link before changing either for the replacement glyph.
fn commit_edited_wrap<C: CellRead>(
    writer: &mut impl Write,
    cells: &[C],
    style: &mut ReplayStyle,
    hyperlink: Option<&C::Link>,
) -> io::Result<bool> {
    let Some(first) = cells.first() else {
        return Ok(false);
    };
    if first.attrs().contains(CellAttrs::WIDE_CHAR)
        && first.hyperlink().as_ref() == hyperlink
        && ReplayStyle::of_cell(first) == *style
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

fn ends_open_cluster(cells: &[impl CellRead]) -> bool {
    cells
        .iter()
        .rev()
        .find(|c| !c.attrs().contains(CellAttrs::WIDE_CHAR_SPACER))
        .is_some_and(|c| c.zerowidth().last() == Some(&'\u{200d}') || unpaired_indicator(c))
}

fn wide_indicator(cell: &impl CellRead) -> bool {
    matches!(cell.ch(), '\u{1f1e6}'..='\u{1f1ff}') && cell.attrs().contains(CellAttrs::WIDE_CHAR)
}

pub(super) fn unpaired_indicator(cell: &impl CellRead) -> bool {
    wide_indicator(cell) && cell.zerowidth().is_empty()
}

fn follows_indicator(cells: &[impl CellRead], col: usize) -> bool {
    col >= 2 && unpaired_indicator(&cells[col - 2])
}

/// Returns whether painting this cell used the saved cursor.
fn write_row_cell<W: Write>(
    writer: &mut W,
    cells: &[impl CellRead],
    col: usize,
    clustered: bool,
    erased_wrap: bool,
) -> io::Result<bool> {
    let cell = &cells[col];
    let ch = if cell.ch() == '\t' { ' ' } else { cell.ch() };
    if erased_wrap && ch == ' ' && cell.zerowidth().is_empty() {
        // Restore the erase background without printing a replacement
        // space, which would turn the preceding padding into a real cell.
        writer.write_all(b"\x1b[X\x1b[C")?;
        return Ok(false);
    }
    // Each independent indicator needs mode 2027 for its two columns,
    // but two successive indicators in that mode would form one flag.
    let indicator = clustered && wide_indicator(cell);
    if indicator && cell.zerowidth().is_empty() && cells.get(col + 2).is_some_and(wide_indicator) {
        writer.write_all("界".as_bytes())?;
        return Ok(false);
    }
    write_cell_text(writer, cell, ch, clustered && follows_joiner(&cells[..col]))?;
    if !indicator || !follows_indicator(cells, col) {
        return Ok(false);
    }
    // Fill the reserved columns from right to left, saving the final
    // pen and pending wrap. A real flag stays together in one cell.
    writer.write_all(b"\x1b7")?;
    let mut style = ReplayStyle::of_cell(cell);
    let mut pos = col;
    while follows_indicator(cells, pos) {
        pos -= 2;
        let earlier = &cells[pos];
        write!(writer, "\x1b[{}G", pos + 1)?;
        let next = ReplayStyle::of_cell(earlier);
        if next != style {
            next.transition(style, writer)?;
            style = next;
        }
        write_replay_hyperlink(writer, earlier.hyperlink().as_ref())?;
        write_cell_text(writer, earlier, earlier.ch(), false)?;
    }
    writer.write_all(b"\x1b8")?;
    Ok(true)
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

pub(crate) fn change_pen<W: Write, L: LinkRead>(
    writer: &mut W,
    from: &CursorTemplate<L>,
    to: &CursorTemplate<L>,
) -> io::Result<()> {
    ReplayStyle::of_template(to).transition(ReplayStyle::of_template(from), writer)?;
    if from.hyperlink.is_some() || to.hyperlink.is_some() {
        write_replay_hyperlink(writer, to.hyperlink.as_ref())?;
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

// A repaint can change color on every cell. Each SGR component fits
// in one byte, so encode its decimal digits without formatting machinery.
#[inline]
fn color_param(writer: &mut impl Write, value: u8) -> io::Result<()> {
    let ones = b'0' + value % 10;
    let tens = b'0' + value / 10 % 10;
    match value {
        0..=9 => writer.write_all(&[b';', ones]),
        10..=99 => writer.write_all(&[b';', tens, ones]),
        _ => writer.write_all(&[b';', b'0' + value / 100, tens, ones]),
    }
}

fn write_color_sgr(writer: &mut impl Write, color: CellColor, code: u8) -> io::Result<()> {
    match color {
        CellColor::Named(named) if code == 58 => {
            if let Some(index) = named_color_index(named) {
                writer.write_all(b";58;5")?;
                color_param(writer, index)?;
            }
            Ok(())
        }
        CellColor::Named(named) => color_param(writer, named_color_sgr(named, code == 38)),
        CellColor::Indexed(index) => {
            color_param(writer, code)?;
            writer.write_all(b";5")?;
            color_param(writer, index)
        }
        CellColor::Rgb(r, g, b) => {
            color_param(writer, code)?;
            writer.write_all(b";2")?;
            color_param(writer, r)?;
            color_param(writer, g)?;
            color_param(writer, b)
        }
    }
}

fn named_color_sgr(color: NamedColor, foreground: bool) -> u8 {
    let ansi = |base: u8| if foreground { base } else { base + 10 };
    match color {
        NamedColor::Foreground | NamedColor::BrightForeground | NamedColor::DimForeground => 39,
        NamedColor::Background => 49,
        NamedColor::Cursor => ansi(39),
        _ => match named_color_index(color) {
            Some(index @ 0..=7) => ansi(30 + index),
            Some(index) => ansi(90 + (index - 8)),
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

    #[test]
    fn replay_keeps_decimal_color_channels_at_all_widths() {
        for channel in 0..=u8::MAX {
            let style = ReplayStyle {
                fg: CellColor::Rgb(channel, 255 - channel, 0),
                bg: CellColor::Indexed(channel),
                underline_color: Some(CellColor::Indexed(channel)),
                ..ReplayStyle::default()
            };
            let mut bytes = Vec::new();
            style.write_sgr(&mut bytes).unwrap();
            assert_eq!(
                bytes,
                format!(
                    "\x1b[0;38;2;{channel};{};0;48;5;{channel};58;5;{channel}m",
                    255 - channel
                )
                .as_bytes()
            );
        }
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
}
