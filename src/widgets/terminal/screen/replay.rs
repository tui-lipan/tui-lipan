//! Replay streams: terminal state written back out as VT bytes, for any engine.

use std::io::{self, Write};
use unicode_width::UnicodeWidthChar;

use super::engine::{
    CellAttrs, CellColor, CellRead, CursorTemplate, LinkRead, NamedColor, RowRead, TerminalEngine,
};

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
    if !include_scrollback && engine.replay_needs_alt_clear() {
        // DECSET 1049 used the saved primary pen to erase the alternate
        // grid. Clear it again after SGR 0 so omitted blanks stay default,
        // including cells added by a resize or retained from mode 47.
        writer.write_all(b"\x1b[2J")?;
    }
    let mut style = ReplayStyle::default();
    let mut hyperlink: Option<E::Link> = None;
    let mut pending_wrap = false;
    let mut used_saved_cursor = false;
    // The receiver may reset DEC 2027 to a different value. Establish it
    // explicitly before the first glyph whose width could depend on it.
    let modes = engine.replay_grapheme_modes();
    let mut clustered = None;

    let mut plain = String::new();
    for absolute in start..end {
        before_line(writer, absolute - start, pending_wrap)?;
        // Every hard line break below restores default SGR. A preceding
        // hyperlink or pending wrap still needs the ordinary cell path.
        if absolute < history && !pending_wrap && hyperlink.is_none() {
            plain.clear();
            if engine.plain_replay_row(absolute, &mut plain) {
                plain.push_str("\r\n");
                writer.write_all(plain.as_bytes())?;
                continue;
            }
        }
        let row = engine.row(absolute);
        let cells = row.cells();
        let wrapline = row.wrapped();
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
        for (col, cell) in cells[..end_col].iter().enumerate() {
            if cell.attrs().intersects(CellAttrs::SPACERS) {
                continue;
            }
            let next_hyperlink = cell.hyperlink();
            if next_hyperlink != hyperlink {
                write_replay_hyperlink(writer, next_hyperlink.as_ref())?;
                hyperlink = next_hyperlink;
            }
            let next_style = ReplayStyle::of_cell(cell);
            if next_style != style {
                next_style.write_sgr(writer)?;
                style = next_style;
            }
            if modes.is_some()
                && (!cell.zerowidth().is_empty()
                    || matches!(cell.ch(), '\u{1f1e6}'..='\u{1f1ff}' | '\u{1f3fb}'..='\u{1f3ff}')
                    || (clustered == Some(true)
                        && !cell.ch().is_ascii()
                        // Standalone glyphs have the same width in either mode.
                        // A spacer would hide the actual preceding cluster.
                        && !cells[..col].last().is_some_and(|prev|
                            !prev.attrs().intersects(CellAttrs::SPACERS)
                            && super::engine::simple_grapheme_break(prev, cell.ch()))))
            {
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
            write_cell_text(writer, cell, if tab { ' ' } else { cell.ch() })?;
            if narrow_margin {
                writer.write_all(b"\x1b[?7h")?;
            }
            if tab && wrapline && col + 1 == cells.len() {
                // HT with a pending wrap would advance a row instead of marking
                // the blank. Save that wrap with DECSC, cancel it with CUF
                // (clamped at the margin), annotate, then restore it with DECRC.
                // This must happen before the row can scroll into history.
                writer.write_all(b"\x1b7\x1b[C\t\x1b8")?;
                used_saved_cursor = true;
            } else if tab {
                // Return to the next column regardless of the tab stops.
                write!(writer, "\x1b[{}G\t\x1b[{}G", col + 1, col + 2)?;
            }
        }
        pending_wrap = wrapline;
        if absolute + 1 != end && !wrapline {
            if style != ReplayStyle::default() {
                ReplayStyle::default().write_sgr(writer)?;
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
    writer.write_all(b"\x1b[0m")?;
    if used_saved_cursor {
        // Recreate the reset saved cursor before write_cursor installs the
        // live one. A later DECRC must not revive our temporary pending wrap.
        writer.write_all(b"\x1b[H\x1b7")?;
    }
    Ok(())
}

/// Use scalar mode for separate cells even when a neighboring glyph could
/// join them. A width change (VS15/VS16 or a regional indicator) or a
/// nonzero-width suffix (flags, modifiers and ZWJ emoji) requires mode 2027.
fn needs_clustering(cell: &impl CellRead) -> bool {
    let wide = cell.attrs().contains(CellAttrs::WIDE_CHAR);
    wide != (cell.ch().width() == Some(2))
        || cell
            .zerowidth()
            .iter()
            .any(|c| c.width().is_some_and(|width| width != 0))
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
    let mut origin = 0;
    let place = |writer: &mut W,
                 point: super::engine::GridPoint,
                 pending,
                 origin,
                 pen: &CursorTemplate<E::Link>| {
        let y = (point.line.max(0) as usize).min(rows as usize - 1);
        let x = point.column.min(cols as usize - 1);
        let row = y.saturating_sub(origin) + 1;
        let mut placed = false;
        if pending {
            let line = engine.row(engine.history_size() + y);
            placed = write_pending(writer, line.cells(), row, x, engine.replay_grapheme_modes())?;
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
                    let line = engine.row(engine.history_size() + other);
                    if write_pending(
                        writer,
                        line.cells(),
                        other - origin + 1,
                        x,
                        engine.replay_grapheme_modes(),
                    )? {
                        writer.write_all(motion)?;
                        placed = true;
                        break;
                    }
                }
            }
        }
        if !placed {
            write!(writer, "\x1b[{row};{}H", x + 1)?;
        }
        ReplayStyle::of_template(pen).write_sgr(writer)?;
        write_replay_hyperlink(writer, pen.hyperlink.as_ref())
    };

    if let Some(saved) = state.as_ref().and_then(|s| s.saved.as_ref()) {
        place(writer, saved.point, saved.pending_wrap, 0, &saved.pen)?;
        writer.write_all(b"\x1b7")?;
    }
    // Avoid restricting or shifting the alternate grid during its repaint.
    let modes = state.as_ref().filter(|_| visible);
    if let Some(s) = modes {
        if s.margins != (0..rows as usize) {
            write!(writer, "\x1b[{};{}r", s.margins.start + 1, s.margins.end)?;
        }
        // DECRC can leave a cursor outside the current margins. In
        // that case DECOM would clamp CUP onto a different row.
        if s.origin && s.margins.contains(&(engine.cursor().line.max(0) as usize)) {
            write_dec_mode(writer, 6, true)?;
            origin = s.margins.start;
        }
    }
    place(
        writer,
        engine.cursor(),
        state.as_ref().is_some_and(|s| s.pending_wrap),
        origin,
        &engine.cursor_template(),
    )?;
    if let Some(s) = modes {
        if s.insert {
            writer.write_all(b"\x1b[4h")?;
        }
        if s.newline {
            writer.write_all(b"\x1b[20h")?;
        }
    }
    Ok(())
}

/// CUP alone cannot restore the deferred advance after the last column.
/// Redraw just the margin glyph under its original pen, then put the live
/// pen back. A right half must be redrawn starting at its leading cell.
fn write_pending<W: Write>(
    writer: &mut W,
    cells: &[impl CellRead],
    row: usize,
    x: usize,
    modes: Option<(bool, bool)>,
) -> io::Result<bool> {
    let last = cells.len() - 1;
    let start = last.saturating_sub(usize::from(
        cells[last].attrs().contains(CellAttrs::WIDE_CHAR_SPACER),
    ));
    let cell = &cells[start];
    // Preserve structural padding and HT annotations that printing a space
    // would destroy. A custom backtab target cannot be inferred from CUP.
    if cell.attrs().intersects(CellAttrs::SPACERS)
        || cell.ch() == '\t'
        // A width-changing sequence can temporarily split its old glyph
        // and erase padding in the previous row. Never overwrite it.
        || (cell.ch().width() == Some(2)) != (start != last)
        || (cell.attrs().contains(CellAttrs::WIDE_CHAR) && !cell.zerowidth().is_empty())
        || (x != last && !x.is_multiple_of(8))
    {
        return Ok(false);
    }
    write!(writer, "\x1b[{row};{}H", start + 1)?;
    ReplayStyle::of_cell(cell).write_sgr(writer)?;
    write_replay_hyperlink(writer, cell.hyperlink().as_ref())?;
    let clustered = needs_clustering(cell);
    let change = modes.is_some_and(|(_, active)| active != clustered);
    if change {
        write_dec_mode(writer, 2027, clustered)?;
    }
    write_cell_text(writer, cell, cell.ch())?;
    if change {
        write_dec_mode(writer, 2027, !clustered)?;
    }
    if x < last {
        write!(writer, "\x1b[{}Z", last.div_ceil(8) - x / 8)?;
    }
    Ok(true)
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
        | CellAttrs::STRIKEOUT.bits(),
);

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

    fn write_sgr<W: Write>(self, writer: &mut W) -> io::Result<()> {
        let mut params = vec!["0".to_string()];
        let attrs = self.attrs;
        if attrs.contains(CellAttrs::BOLD) {
            params.push("1".to_string());
        }
        if attrs.contains(CellAttrs::DIM) {
            params.push("2".to_string());
        }
        if attrs.contains(CellAttrs::ITALIC) {
            params.push("3".to_string());
        }
        if attrs.contains(CellAttrs::DOUBLE_UNDERLINE) {
            params.push("4:2".to_string());
        } else if attrs.contains(CellAttrs::UNDERCURL) {
            params.push("4:3".to_string());
        } else if attrs.contains(CellAttrs::DOTTED_UNDERLINE) {
            params.push("4:4".to_string());
        } else if attrs.contains(CellAttrs::DASHED_UNDERLINE) {
            params.push("4:5".to_string());
        } else if attrs.contains(CellAttrs::UNDERLINE) {
            params.push("4".to_string());
        }
        if attrs.contains(CellAttrs::INVERSE) {
            params.push("7".to_string());
        }
        if attrs.contains(CellAttrs::HIDDEN) {
            params.push("8".to_string());
        }
        if attrs.contains(CellAttrs::STRIKEOUT) {
            params.push("9".to_string());
        }
        push_color_sgr(&mut params, self.fg, true);
        push_color_sgr(&mut params, self.bg, false);
        if let Some(color) = self.underline_color {
            push_underline_color_sgr(&mut params, color);
        }
        write!(writer, "\x1b[{}m", params.join(";"))
    }
}

pub(super) fn write_dec_mode<W: Write>(writer: &mut W, mode: u16, enabled: bool) -> io::Result<()> {
    let suffix = if enabled { 'h' } else { 'l' };
    write!(writer, "\x1b[?{mode}{suffix}")
}

fn write_cell_text<W: Write>(writer: &mut W, cell: &impl CellRead, ch: char) -> io::Result<()> {
    let mut buf = [0; 4];
    writer.write_all(ch.encode_utf8(&mut buf).as_bytes())?;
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

fn push_color_sgr(params: &mut Vec<String>, color: CellColor, foreground: bool) {
    match color {
        CellColor::Named(named) => {
            let value = named_color_sgr(named, foreground);
            params.push(value.to_string());
        }
        CellColor::Indexed(index) => {
            params.push(if foreground { "38" } else { "48" }.to_string());
            params.push("5".to_string());
            params.push(index.to_string());
        }
        CellColor::Rgb(r, g, b) => {
            params.push(if foreground { "38" } else { "48" }.to_string());
            params.push("2".to_string());
            params.push(r.to_string());
            params.push(g.to_string());
            params.push(b.to_string());
        }
    }
}

fn push_underline_color_sgr(params: &mut Vec<String>, color: CellColor) {
    match color {
        CellColor::Named(named) => {
            if let Some(index) = named_color_index(named) {
                params.push("58".to_string());
                params.push("5".to_string());
                params.push(index.to_string());
            }
        }
        CellColor::Indexed(index) => {
            params.push("58".to_string());
            params.push("5".to_string());
            params.push(index.to_string());
        }
        CellColor::Rgb(r, g, b) => {
            params.push("58".to_string());
            params.push("2".to_string());
            params.push(r.to_string());
            params.push(g.to_string());
            params.push(b.to_string());
        }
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
        original
            .process_bytes(b"\x1b]8;;https://example.test/\x1b\\link\r\n\x1b]8;;\x1b\\plain\r\n");
        original.process_bytes(b"x\ty\r\n\r\n\x1b[34mblue\x1b[m\r\nend\r\n");
        let bytes = original.export_replay_bytes();
        let mut restored = TerminalScreen::with_engine(TerminalEngineKind::Native, 3, 32, 100);
        restored.process_bytes(&bytes);
        assert_eq!(
            restored.text_lines(0, restored.total_text_lines()),
            original.text_lines(0, original.total_text_lines())
        );
        assert_eq!(restored.export_replay_bytes(), bytes);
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
