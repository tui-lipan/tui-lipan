//! What a painted cell holds that Ratatui's cell has no room for: the underline's shape, an
//! underline color the terminal is not sent, and the hyperlink the cell belongs to.
//!
//! Painting moves, copies, blends and overwrites cells in many places, so while a frame is being
//! painted these travel *inside* the cell, in modifier bits Ratatui does not use, and follow it
//! through every one of those operations without any of them knowing. A link is too large for
//! that: its cell carries a mark, and [`PaintExtras`] remembers what was linked at that position,
//! which holds only while the mark and the glyph are both still there.
//!
//! [`PaintExtras::settle`] ends a paint. It moves everything into a [`CellExtras`] table and
//! leaves the buffer as Ratatui would have had it, so neither diffing nor the bytes a terminal
//! receives depend on any of this. [`CellExtras::embed`] is the inverse, for a paint that starts
//! from cells already settled.

use std::cell::RefCell;
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, HashMap};
use std::hash::Hasher;
use std::ops::Range;

use ratatui::buffer::{Buffer, Cell as BufferCell};
use ratatui::layout::Rect as RRect;
use ratatui::style::{Color as RColor, Modifier, Style as RStyle};

use crate::capture::UnderlineStyle;
use crate::host::Hyperlink;

/// The underline's shape: zero for a single line. Means nothing without `UNDERLINED`.
const SHAPE: u16 = 0b111 << 9;
const SHAPE_SHIFT: u32 = 9;
/// The cell's underline color is for the frame alone; the terminal is sent none.
const FRAME_COLOR: u16 = 1 << 12;
/// [`PaintExtras`] may hold a link for this position.
const LINKED: u16 = 1 << 13;

const ALL: u16 = SHAPE | FRAME_COLOR | LINKED;
const _: () = assert!(
    Modifier::all().bits() & ALL == 0,
    "ratatui gained modifiers where painting keeps cell extras"
);

const fn bits(bits: u16) -> Modifier {
    Modifier::from_bits_retain(bits)
}

/// `style`, made to replace the extras of what it replaces: the underline's shape when it sets
/// the underline, and the color kept from the terminal when it sets one of its own.
pub(crate) fn replacing_extras(mut style: RStyle, sets_underline: bool) -> RStyle {
    let shape = if sets_underline { SHAPE } else { 0 };
    let color = if style.underline_color.is_some() {
        FRAME_COLOR
    } else {
        0
    };
    style.sub_modifier.remove(bits(ALL));
    style.sub_modifier.insert(bits(shape | color));
    style
}

/// Whether two cells hold the same modifiers and underline color for a terminal.
pub(crate) fn same_terminal_decoration(left: &BufferCell, right: &BufferCell) -> bool {
    let modifiers = |cell: &BufferCell| cell.modifier.bits() & !ALL;
    modifiers(left) == modifiers(right)
        && terminal_underline_color(left) == terminal_underline_color(right)
}

/// Copy `from`'s modifiers and underline color, which only mean anything together.
pub(crate) fn copy_decoration(cell: &mut BufferCell, from: &BufferCell) {
    cell.modifier = from.modifier;
    cell.underline_color = from.underline_color;
}

/// Take over `from`'s underline color where `cell` has none of its own.
pub(crate) fn inherit_underline_color(cell: &mut BufferCell, from: &BufferCell) {
    if terminal_underline_color(from) != RColor::Reset {
        if terminal_underline_color(cell) == RColor::Reset {
            cell.underline_color = from.underline_color;
            cell.modifier.remove(bits(FRAME_COLOR));
        }
    } else if cell.underline_color == RColor::Reset {
        cell.underline_color = from.underline_color;
        cell.modifier
            .insert(bits(from.modifier.bits() & FRAME_COLOR));
    }
}

/// Whether the cell has no modifier and no underline color for a terminal.
pub(crate) fn is_undecorated_for_terminal(cell: &BufferCell) -> bool {
    cell.modifier.bits() & !ALL == 0 && terminal_underline_color(cell) == RColor::Reset
}

/// Drop every modifier, and an underline color the terminal was never to have.
pub(crate) fn clear_modifiers(cell: &mut BufferCell) {
    cell.underline_color = terminal_underline_color(cell);
    cell.modifier = Modifier::empty();
}

/// Drop what only holds at the position the cell was painted at, for a copy of it elsewhere.
pub(crate) fn detach(cell: &mut BufferCell) {
    cell.modifier.remove(bits(LINKED));
}

fn terminal_underline_color(cell: &BufferCell) -> RColor {
    if cell.modifier.bits() & FRAME_COLOR == 0 {
        cell.underline_color
    } else {
        RColor::Reset
    }
}

fn shape_bits(style: UnderlineStyle) -> u16 {
    let value = match style {
        UnderlineStyle::Single => 0,
        UnderlineStyle::Double => 1,
        UnderlineStyle::Curly => 2,
        UnderlineStyle::Dotted => 3,
        UnderlineStyle::Dashed => 4,
    };
    value << SHAPE_SHIFT
}

fn shape_from(modifier: u16) -> UnderlineStyle {
    match (modifier & SHAPE) >> SHAPE_SHIFT {
        1 => UnderlineStyle::Double,
        2 => UnderlineStyle::Curly,
        3 => UnderlineStyle::Dotted,
        4 => UnderlineStyle::Dashed,
        _ => UnderlineStyle::Single,
    }
}

/// Set the shape and color of an underline the cell already has. The color reaches the frame and
/// not the terminal, and gives way to one a style set for both.
fn set_underline(cell: &mut BufferCell, style: UnderlineStyle, color: Option<RColor>) {
    if !cell.modifier.contains(Modifier::UNDERLINED) {
        return;
    }
    cell.modifier.remove(bits(SHAPE));
    cell.modifier.insert(bits(shape_bits(style)));
    if let Some(color) = color
        && terminal_underline_color(cell) == RColor::Reset
    {
        cell.underline_color = color;
        cell.modifier.insert(bits(FRAME_COLOR));
    }
}

fn glyph_hash(cell: &BufferCell) -> u64 {
    let mut hasher = DefaultHasher::new();
    hasher.write(cell.symbol().as_bytes());
    hasher.finish()
}

/// The extras of the paint in progress, then of the paint that just ended.
#[derive(Default)]
pub(crate) struct PaintExtras {
    links: RefCell<HashMap<(u16, u16), (u64, Hyperlink)>>,
    settled: RefCell<CellExtras>,
}

impl PaintExtras {
    /// Give the underlined cells among `columns` of `row` an underline's shape and color.
    #[cfg(feature = "terminal")]
    pub(crate) fn underline(
        &self,
        buffer: &mut Buffer,
        row: u16,
        columns: Range<u16>,
        style: UnderlineStyle,
        color: Option<RColor>,
    ) {
        for x in columns {
            if let Some(cell) = buffer.cell_mut((x, row)) {
                set_underline(cell, style, color);
            }
        }
    }

    /// Make `columns` of `row` part of `link`, as they are painted now.
    #[cfg(feature = "terminal")]
    pub(crate) fn link(
        &self,
        buffer: &mut Buffer,
        row: u16,
        columns: Range<u16>,
        link: &Hyperlink,
    ) {
        for x in columns {
            if let Some(cell) = buffer.cell_mut((x, row)) {
                self.link_cell(cell, (x, row), link);
            }
        }
    }

    fn link_cell(&self, cell: &mut BufferCell, position: (u16, u16), link: &Hyperlink) {
        cell.modifier.insert(bits(LINKED));
        self.links
            .borrow_mut()
            .insert(position, (glyph_hash(cell), link.clone()));
    }

    /// Move the extras out of `areas` of `buffer`, for [`Self::take`].
    pub(crate) fn settle(&self, buffer: &mut Buffer, areas: impl IntoIterator<Item = RRect>) {
        let mut settled = CellExtras::default();
        let links = std::mem::take(&mut *self.links.borrow_mut());
        for area in areas {
            let area = area.intersection(buffer.area);
            if area.is_empty() {
                continue;
            }
            for y in area.top()..area.bottom() {
                let start = buffer.index_of(area.left(), y);
                let row = &mut buffer.content[start..start + usize::from(area.width)];
                let mut entries = Vec::new();
                for (x, cell) in (area.left()..).zip(row) {
                    if cell.modifier.bits() & ALL != 0
                        && let Some(extra) = settle_cell(cell, links.get(&(x, y)))
                    {
                        entries.push((x, extra));
                    }
                }
                settled.insert(y, entries);
            }
        }
        *self.settled.borrow_mut() = settled;
    }

    /// What the paint that just ended settled.
    pub(crate) fn take(&self) -> CellExtras {
        std::mem::take(&mut self.settled.borrow_mut())
    }
}

/// Take the extras out of one cell, leaving it as the terminal is to have it.
fn settle_cell(cell: &mut BufferCell, link: Option<&(u64, Hyperlink)>) -> Option<CellExtra> {
    let carried = cell.modifier.bits() & ALL;
    let underlined = cell.modifier.contains(Modifier::UNDERLINED);
    let mut extra = CellExtra::default();
    if underlined {
        extra.underline =
            Some(shape_from(carried)).filter(|shape| *shape != UnderlineStyle::Single);
    }
    if carried & FRAME_COLOR != 0 {
        extra.underline_color = Some(cell.underline_color).filter(|_| underlined);
        cell.underline_color = RColor::Reset;
    }
    if carried & LINKED != 0
        && let Some((glyph, link)) = link
        && *glyph == glyph_hash(cell)
    {
        extra.link = Some(link.clone());
    }
    cell.modifier.remove(bits(ALL));
    (extra != CellExtra::default()).then_some(extra)
}

/// What one cell holds beyond Ratatui's.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct CellExtra {
    /// `None` when the underline, if any, is a single line.
    pub(crate) underline: Option<UnderlineStyle>,
    pub(crate) underline_color: Option<RColor>,
    pub(crate) link: Option<Hyperlink>,
}

/// The extras of a settled buffer, by the buffer's own rows and columns. Cells without any have
/// no entry, and rows without any have none either.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct CellExtras {
    rows: BTreeMap<u16, Vec<(u16, CellExtra)>>,
}

impl CellExtras {
    #[cfg(feature = "terminal")]
    pub(crate) fn crop(&self, rect: RRect) -> Self {
        let mut cropped = Self::default();
        for y in rect.y..rect.bottom() {
            cropped.insert(
                y - rect.y,
                self.within(y, rect.x..rect.right())
                    .iter()
                    .map(|(x, extra)| (x - rect.x, extra.clone()))
                    .collect(),
            );
        }
        cropped
    }

    /// Add to `row` entries for columns it has none for.
    fn insert(&mut self, row: u16, entries: Vec<(u16, CellExtra)>) {
        if entries.is_empty() {
            return;
        }
        let row = self.rows.entry(row).or_default();
        row.extend(entries);
        row.sort_unstable_by_key(|(x, _)| *x);
    }

    pub(crate) fn row(&self, row: u16) -> &[(u16, CellExtra)] {
        self.rows.get(&row).map_or(&[], Vec::as_slice)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// The columns of `row` that `columns` covers.
    fn within(&self, row: u16, columns: Range<u16>) -> &[(u16, CellExtra)] {
        let entries = self.row(row);
        let start = entries.partition_point(|(x, _)| *x < columns.start);
        let end = entries.partition_point(|(x, _)| *x < columns.end);
        entries.get(start..end).unwrap_or(&[])
    }

    pub(crate) fn get(&self, x: u16, y: u16) -> Option<&CellExtra> {
        let row = self.row(y);
        let index = row.binary_search_by_key(&x, |(at, _)| *at).ok()?;
        row.get(index).map(|(_, extra)| extra)
    }

    #[cfg(test)]
    pub(crate) fn insert_for_test(&mut self, x: u16, y: u16, extra: CellExtra) {
        self.insert(y, vec![(x, extra)]);
    }

    /// The columns of `row`, among `columns`, between the first and last where `other` differs.
    pub(crate) fn changed(
        &self,
        other: &Self,
        row: u16,
        columns: &Range<u16>,
    ) -> Option<Range<u16>> {
        let here = self.within(row, columns.clone());
        let there = other.within(row, columns.clone());
        if here == there {
            return None;
        }
        let prefix = here.iter().zip(there).take_while(|(a, b)| a == b).count();
        let (here, there) = (&here[prefix..], &there[prefix..]);
        let suffix = here
            .iter()
            .rev()
            .zip(there.iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        let rest = |entries: &[(u16, CellExtra)]| {
            let entries = &entries[..entries.len() - suffix];
            Some((entries.first()?.0, entries.last()?.0))
        };
        match (rest(here), rest(there)) {
            (Some(a), Some(b)) => Some(a.0.min(b.0)..a.1.max(b.1) + 1),
            (Some(a), None) | (None, Some(a)) => Some(a.0..a.1 + 1),
            (None, None) => None,
        }
    }

    /// Replace what `area` holds with what `other` holds there.
    pub(crate) fn replace_area(&mut self, area: RRect, other: &Self) {
        if self.is_empty() && other.is_empty() {
            return;
        }
        for y in area.top()..area.bottom() {
            let columns = area.left()..area.right();
            let next = other.within(y, columns.clone());
            match self.rows.get_mut(&y) {
                Some(row) => {
                    let start = row.partition_point(|(x, _)| *x < columns.start);
                    let end = row.partition_point(|(x, _)| *x < columns.end);
                    row.splice(start..end, next.iter().cloned());
                    if row.is_empty() {
                        self.rows.remove(&y);
                    }
                }
                None if !next.is_empty() => {
                    self.rows.insert(y, next.to_vec());
                }
                None => {}
            }
        }
    }

    /// Move `rows` up by `delta` rows, or down when it is negative. What leaves the range is
    /// dropped and the rows exposed hold nothing.
    pub(crate) fn scroll(&mut self, rows: &Range<u16>, delta: i16) {
        if self.is_empty() {
            return;
        }
        let moved: Vec<_> = rows
            .clone()
            .filter_map(|row| self.rows.remove(&row).map(|entries| (row, entries)))
            .collect();
        for (row, entries) in moved {
            let Ok(target) = u16::try_from(i32::from(row) - i32::from(delta)) else {
                continue;
            };
            if rows.contains(&target) {
                self.rows.insert(target, entries);
            }
        }
    }

    /// Put `area`'s extras back into the settled cells of `buffer`, for a paint over them.
    pub(crate) fn embed(&self, buffer: &mut Buffer, area: RRect, paint: &PaintExtras) {
        let area = area.intersection(buffer.area);
        for y in area.top()..area.bottom() {
            for (x, extra) in self.within(y, area.left()..area.right()) {
                let cell = &mut buffer[(*x, y)];
                self::embed(cell, extra);
                if let Some(link) = &extra.link {
                    paint.link_cell(cell, (*x, y), link);
                }
            }
        }
    }
}

/// Put an extra back into a settled cell, except its link, which belongs to a position.
pub(crate) fn embed(cell: &mut BufferCell, extra: &CellExtra) {
    if extra.underline.is_some() || extra.underline_color.is_some() {
        set_underline(
            cell,
            extra.underline.unwrap_or(UnderlineStyle::Single),
            extra.underline_color,
        );
    }
}

#[cfg(all(test, feature = "terminal"))]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;
    use crate::backend::ratatui_backend::capture_render::{
        CaptureInteraction, RenderedBuffer, render_to_buffer_with_interaction,
    };
    use crate::core::element::Element;
    use crate::core::node::NodeTree;
    use crate::host::CellGrid;
    use crate::layout::LayoutEngine;
    use crate::style::{Color, Length, Rect, Span, Style};
    use crate::widgets::{Terminal, TerminalDecoration, TerminalScreen, Text, ZStack};

    const VIEWPORT: Rect = Rect {
        x: 0,
        y: 0,
        w: 12,
        h: 2,
    };

    fn paint(root: Element) -> RenderedBuffer {
        let mut tree = NodeTree::new();
        LayoutEngine::reconcile_with_focus(&mut tree, &root, VIEWPORT, None);
        render_to_buffer_with_interaction(&tree, VIEWPORT, CaptureInteraction::default(), 0, None)
    }

    fn pane(output: &str) -> Terminal {
        let mut screen = TerminalScreen::new(VIEWPORT.h, VIEWPORT.w, 0);
        screen.process_bytes(output.as_bytes());
        Terminal::new()
            .border(false)
            .screen(Rc::new(RefCell::new(screen)))
    }

    /// Every underline shape and color, and a link, over plain, wide and blank cells.
    const DECORATED: &str = "\x1b[4:2ma\x1b[4:3;58;5;1mb界\x1b[4:4m \x1b[4:5;58;2;1;2;3mc\x1b[0m\
         \x1b]8;;https://e.com\x1b\\li k\x1b]8;;\x1b\\";
    /// The same, as a terminal is sent it.
    const PLAIN: &str = "\x1b[4ma\x1b[4mb界 c\x1b[0mli k";

    #[test]
    fn a_pane_keeps_what_a_terminal_is_not_sent() {
        let decorated = paint(pane(DECORATED).into());
        assert_eq!(decorated.buffer, paint(pane(PLAIN).into()).buffer);

        let grid = CellGrid::new(&decorated.buffer, &decorated.extras);
        let underlines: Vec<_> = grid
            .row(0)
            .take(7)
            .map(|cell| (cell.modifiers().underline, cell.underline_color()))
            .collect();
        let curly = (Some(UnderlineStyle::Curly), Color::Red);
        assert_eq!(
            underlines,
            [
                (Some(UnderlineStyle::Double), Color::Reset),
                curly,
                curly,
                underlines[3],
                (Some(UnderlineStyle::Dotted), Color::Red),
                (Some(UnderlineStyle::Dashed), Color::Rgb(1, 2, 3)),
                (None, Color::Reset),
            ]
        );
        assert_eq!(grid.row(0).map(|cell| cell.width()).nth(2), Some(2));
        assert!(
            grid.row(0)
                .nth(3)
                .is_some_and(|cell| cell.is_continuation())
        );
        let linked: String = grid
            .row(0)
            .filter(|cell| {
                cell.hyperlink()
                    .is_some_and(|link| link.uri() == "https://e.com")
            })
            .map(|cell| cell.symbol())
            .collect();
        assert_eq!(linked, "li k");
    }

    #[test]
    fn what_paints_over_a_pane_takes_its_place() {
        let covered = |over: Text| {
            paint(
                ZStack::new()
                    .child(pane(DECORATED))
                    .child(over.width(Length::Px(12)).height(Length::Px(1)))
                    .into(),
            )
        };
        let opaque = covered(Text::new("xxxxxxxxxxxx").style(Style::new().bg(Color::Blue)));
        let grid = CellGrid::new(&opaque.buffer, &opaque.extras);
        assert!(grid.row(0).all(|cell| cell.hyperlink().is_none()));

        // An underline of its own replaces the program's, shape and all.
        let over = Style::new()
            .bg(Color::Blue)
            .underline()
            .underline_color(Color::Green);
        let underlined = covered(Text::new("xxxxxxxxxxxx").style(over));
        let grid = CellGrid::new(&underlined.buffer, &underlined.extras);
        assert!(grid.row(0).all(|cell| {
            cell.modifiers().underline == Some(UnderlineStyle::Single)
                && cell.underline_color() == Color::Green
        }));
    }

    #[test]
    fn decorations_take_underlines_and_links_along_with_their_text() {
        let decorated = paint(
            pane("ab\x1b[4:3m\x1b]8;;https://e.com\x1b\\cd界fg\x1b]8;;\x1b\\\x1b[0m")
                .decorations(vec![
                    TerminalDecoration::label(0, 3, Span::new("++")),
                    TerminalDecoration::overlay(0, 5, Span::new("-")),
                ])
                .into(),
        );
        let grid = CellGrid::new(&decorated.buffer, &decorated.extras);
        let curly: String = grid
            .row(0)
            .filter(|cell| cell.modifiers().underline == Some(UnderlineStyle::Curly))
            .map(|cell| cell.symbol())
            .collect();
        assert_eq!(curly, "cdfg", "{:?}", grid.row(0).collect::<Vec<_>>());
        let linked: String = grid
            .row(0)
            .filter(|cell| cell.hyperlink().is_some())
            .map(|cell| cell.symbol())
            .collect();
        assert_eq!(linked, "cdfg");
    }

    #[test]
    fn a_table_keeps_up_with_moves_and_comes_back_from_a_buffer() {
        let painted = paint(pane(DECORATED).into());
        let area = painted.buffer.area;
        let links = PaintExtras::default();
        let mut buffer = painted.buffer.clone();
        painted.extras.embed(&mut buffer, area, &links);
        assert_ne!(buffer, painted.buffer);
        links.settle(&mut buffer, [area]);
        assert_eq!(buffer, painted.buffer);
        assert_eq!(links.take(), painted.extras);

        let mut moved = painted.extras.clone();
        moved.scroll(&(0..2), -1);
        assert!(moved.row(0).is_empty());
        assert_eq!(moved.row(1), painted.extras.row(0));
        moved.replace_area(RRect::new(1, 1, 11, 1), &CellExtras::default());
        assert_eq!(moved.row(1), &painted.extras.row(0)[..1]);
        moved.scroll(&(0..2), -1);
        assert_eq!(moved, CellExtras::default());
    }
}
