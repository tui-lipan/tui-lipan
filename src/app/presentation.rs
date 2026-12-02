//! The frame the app shows, what of it a host has yet to show, and what waits for that.
//!
//! Painting goes into the [`RetainedFrame`], which records what it changed. [`Presentation::frame`]
//! hands that out under a generation, and [`Presentation::presented`] takes the host's answer for
//! it. Until the answer is yes, the changes are part of the next frame too, and the presentation
//! tokens of the terminals in it are not released.

use std::ops::{Deref, Range};

use ratatui::buffer::{Buffer, Cell};

use crate::backend::ratatui_backend::cell_extras::{CellExtras, embed};
use crate::backend::ratatui_backend::image_target::ImageTarget;
use crate::host::{
    CellGrid, Cursor, Damage, ImageScene, PixelSize, PresentOutcome, PresentationFrame, RowDamage,
    SceneData, Surface, cell_width,
};
use crate::style::Color;
#[cfg(feature = "terminal")]
use crate::widgets::PresentedTerminal;

#[cfg(feature = "image")]
use super::host_images::HostImages;

/// What changed, as a hull of columns for each row that did.
#[derive(Clone, Debug, PartialEq, Eq)]
enum DamageLog {
    Full,
    /// Ascending, each row once.
    Rows(Vec<RowDamage>),
}

impl Default for DamageLog {
    fn default() -> Self {
        Self::Rows(Vec::new())
    }
}

impl DamageLog {
    fn is_empty(&self) -> bool {
        matches!(self, Self::Rows(rows) if rows.is_empty())
    }

    fn add(&mut self, damage: RowDamage) {
        let Self::Rows(rows) = self else {
            return;
        };
        match rows.binary_search_by_key(&damage.row, |known| known.row) {
            Ok(index) => {
                let known = &mut rows[index].columns;
                known.start = known.start.min(damage.columns.start);
                known.end = known.end.max(damage.columns.end);
            }
            Err(index) => rows.insert(index, damage),
        }
    }

    fn merge(&mut self, other: Self) {
        match other {
            Self::Full => *self = Self::Full,
            Self::Rows(rows) => rows.into_iter().for_each(|damage| self.add(damage)),
        }
    }

    fn as_damage(&self) -> Damage<'_> {
        match self {
            Self::Full => Damage::Full,
            Self::Rows(rows) => Damage::Rows(rows),
        }
    }
}

/// The cells of the latest paint and what Ratatui's cannot hold. Every change of either goes
/// through here, so they cannot come apart, and is recorded as damage.
#[derive(Clone, Debug)]
pub(crate) struct RetainedFrame {
    cells: Buffer,
    extras: CellExtras,
    damage: DamageLog,
}

impl PartialEq for RetainedFrame {
    fn eq(&self, other: &Self) -> bool {
        self.cells == other.cells && self.extras == other.extras
    }
}

impl Eq for RetainedFrame {}

#[cfg(test)]
impl From<Buffer> for RetainedFrame {
    fn from(cells: Buffer) -> Self {
        Self::new(cells, CellExtras::default())
    }
}

#[cfg(test)]
impl RetainedFrame {
    pub(crate) fn into_cells(self) -> Buffer {
        self.cells
    }
}

impl Deref for RetainedFrame {
    type Target = Buffer;

    fn deref(&self) -> &Buffer {
        &self.cells
    }
}

impl RetainedFrame {
    pub(crate) fn new(cells: Buffer, extras: CellExtras) -> Self {
        Self {
            cells,
            extras,
            damage: DamageLog::Full,
        }
    }

    pub(crate) fn extras(&self) -> &CellExtras {
        &self.extras
    }

    /// A cell to paint elsewhere: with its extras, but without its link, which belongs here.
    pub(crate) fn detached_cell(&self, x: u16, y: u16) -> Option<Cell> {
        let mut cell = self.cells.cell((x, y))?.clone();
        if let Some(extra) = self.extras.get(x, y) {
            embed(&mut cell, extra);
        }
        Some(cell)
    }

    /// Take over a whole paint.
    pub(crate) fn replace(&mut self, painted: &Buffer, extras: CellExtras) {
        if self.cells.area != painted.area {
            *self = Self::new(painted.clone(), extras);
            return;
        }
        for y in painted.area.top()..painted.area.bottom() {
            self.replace_row(y, painted, &extras);
        }
        self.extras = extras;
    }

    /// Take over the paint of one area, which `painted` covers and no more.
    pub(crate) fn patch(&mut self, painted: &Buffer, extras: &CellExtras) {
        let area = painted.area.intersection(self.cells.area);
        for y in area.top()..area.bottom() {
            self.replace_row(y, painted, extras);
        }
        self.extras.replace_area(area, extras);
    }

    /// Copy row `y` of `painted`, as far as it reaches, and record what that changes.
    fn replace_row(&mut self, y: u16, painted: &Buffer, extras: &CellExtras) {
        let area = painted.area.intersection(self.cells.area);
        let columns = area.left()..area.right();
        let old = row_cells(&self.cells, y, &columns);
        let new = row_cells(painted, y, &columns);
        let differs = |(old, new): (&Cell, &Cell)| old != new;
        let first = old.iter().zip(new).position(differs);
        let last = old.iter().zip(new).rposition(differs);
        let cells = first
            .zip(last)
            .map(|(first, last)| first as u16..last as u16 + 1)
            .map(|changed| columns.start + changed.start..columns.start + changed.end);
        let extras = self.extras.changed(extras, y, &columns);
        let changed = match (&cells, extras) {
            (None, None) => return,
            (Some(cells), None) => cells.clone(),
            (None, Some(extras)) => extras,
            (Some(cells), Some(extras)) => cells.start.min(extras.start)..cells.end.max(extras.end),
        };
        let left = self.cells.area.x;
        let offset = usize::from(columns.start - left);
        let local = changed.start - left..changed.end - left;
        let old = row_cells(&self.cells, y, &(left..self.cells.area.right()));
        let mut damage = whole_glyphs(old, local.clone());
        if let Some(cells) = cells {
            let width = usize::from(self.cells.area.width);
            let start = usize::from(y - self.cells.area.y) * width;
            let row = &mut self.cells.content[start..start + width];
            let range = usize::from(cells.start - left)..usize::from(cells.end - left);
            for (old, new) in row[range.clone()]
                .iter_mut()
                .zip(&new[range.start - offset..range.end - offset])
            {
                if old != new {
                    old.clone_from(new);
                }
            }
        }
        let new = row_cells(&self.cells, y, &(left..self.cells.area.right()));
        let after = whole_glyphs(new, local);
        damage.start = damage.start.min(after.start);
        damage.end = damage.end.max(after.end);
        self.damage.add(RowDamage {
            row: y - self.cells.area.y,
            columns: damage,
        });
    }
}

fn row_cells<'a>(buffer: &'a Buffer, y: u16, columns: &Range<u16>) -> &'a [Cell] {
    let start = buffer.index_of(columns.start, y);
    &buffer.content[start..start + usize::from(columns.end - columns.start)]
}

/// Widen `columns` of a row until no glyph reaches across either end.
fn whole_glyphs(row: &[Cell], mut columns: Range<u16>) -> Range<u16> {
    // No glyph is wider than three columns: two and a standalone sound mark.
    let covers = |start: u16, distance: u16| {
        start
            .checked_sub(distance)
            .and_then(|column| row.get(usize::from(column)))
            .is_some_and(|cell| cell_width(cell) > distance)
    };
    while let Some(distance) = (1..=2).find(|distance| covers(columns.start, *distance)) {
        columns.start -= distance;
    }
    if let Some(reach) = (1..=2)
        .filter_map(|distance| {
            let start = columns.end.checked_sub(distance)?;
            Some(start + cell_width(row.get(usize::from(start))?))
        })
        .max()
    {
        let width = u16::try_from(row.len()).unwrap_or(u16::MAX);
        columns.end = columns.end.max(reach.min(width));
    }
    columns
}

/// What a frame has that the host was not yet known to show.
#[derive(Clone, Debug, Default)]
struct Changes {
    damage: DamageLog,
    cursor: bool,
    images: bool,
    #[cfg(feature = "terminal")]
    tokens: Vec<PresentedTerminal>,
}

impl Changes {
    fn is_empty(&self) -> bool {
        #[cfg(feature = "terminal")]
        let tokens = !self.tokens.is_empty();
        #[cfg(not(feature = "terminal"))]
        let tokens = false;
        self.damage.is_empty() && !self.cursor && !self.images && !tokens
    }

    /// Keep the newest token of each terminal.
    #[cfg(feature = "terminal")]
    fn hold(&mut self, tokens: Vec<PresentedTerminal>) {
        for token in tokens {
            let id = token.stable_terminal_id;
            match self
                .tokens
                .iter_mut()
                .find(|held| held.stable_terminal_id == id)
            {
                Some(held) => held.token = held.token.max(token.token),
                None => self.tokens.push(token),
            }
        }
    }

    /// Make `later` changes part of these.
    fn merge(&mut self, later: Self) {
        self.damage.merge(later.damage);
        self.cursor |= later.cursor;
        self.images |= later.images;
        #[cfg(feature = "terminal")]
        self.hold(later.tokens);
    }
}

/// The retained frame on its way to a host.
#[derive(Default)]
pub(crate) struct Presentation {
    /// The latest paint. `None` when nothing painted so far still holds.
    pub(crate) frame: Option<RetainedFrame>,
    cursor: Option<Cursor>,
    /// What a host that draws images itself draws.
    scene: SceneData,
    #[cfg(feature = "image")]
    images: HostImages,
    generation: u64,
    /// Not yet handed out, besides the retained frame's own damage.
    pending: Changes,
    /// Handed out under the current generation and not yet answered.
    in_flight: Option<Changes>,
    #[cfg(test)]
    shown: Option<RetainedFrame>,
}

impl Presentation {
    /// Forget the retained frame: what is painted next shares nothing with it.
    pub(crate) fn invalidate(&mut self) {
        self.frame = None;
        self.pending.damage = DamageLog::Full;
        self.pending.images = true;
    }

    /// Take over a whole paint.
    pub(crate) fn painted(&mut self, cells: &Buffer, extras: CellExtras) {
        match &mut self.frame {
            Some(frame) => frame.replace(cells, extras),
            None => self.frame = Some(RetainedFrame::new(cells.clone(), extras)),
        }
    }

    /// Take over the images paints left with `target`, if it is a host that draws them.
    #[cfg_attr(not(feature = "image"), allow(unused_variables))]
    pub(crate) fn take_images(&mut self, target: &ImageTarget) {
        #[cfg(feature = "image")]
        if let Some(cell) = target.host_cell() {
            let recorded = target.take_recorded();
            if recorded.is_empty() {
                return;
            }
            for scene in recorded {
                if self.images.record(scene).is_err() {
                    target.defer();
                }
            }
            let scene = self.images.scene(cell, &self.scene);
            self.pending.images |= !scene.draws_like(&self.scene);
            self.scene = scene;
        }
    }

    /// Take panes' new pixels without a paint, for a host whose frame has not moved otherwise.
    /// `false` unless each pane shows its images where they were painted.
    #[cfg(feature = "terminal-images")]
    pub(crate) fn refresh_images(
        &mut self,
        panes: &[(
            crate::core::node::NodeId,
            Vec<crate::widgets::TerminalImagePlacement>,
        )],
        cell: PixelSize,
    ) -> bool {
        if self.frame.is_none() {
            return false;
        }
        for (owner, placements) in panes {
            if !self.images.refresh(*owner, placements, cell) {
                return false;
            }
        }
        let scene = self.images.scene(cell, &self.scene);
        self.pending.images |= !scene.draws_like(&self.scene);
        self.scene = scene;
        true
    }

    /// Take the frames `Image` widgets show now without a paint, for a host whose frame has not
    /// moved otherwise. `false` unless each is the next frame of the picture painted there.
    #[cfg(feature = "image")]
    pub(crate) fn next_image_frames(
        &mut self,
        nodes: &[(
            crate::core::node::NodeId,
            &crate::widgets::internal::ImageNode,
        )],
        cell: PixelSize,
    ) -> bool {
        if self.frame.is_none() || !self.images.next_frames(nodes) {
            return false;
        }
        let scene = self.images.scene(cell, &self.scene);
        self.pending.images |= !scene.draws_like(&self.scene);
        self.scene = scene;
        true
    }

    /// The images a host would draw, and where each shows.
    #[cfg(all(test, feature = "terminal-images"))]
    pub(crate) fn scene_for_test(
        &self,
    ) -> (
        Vec<crate::host::ImagePlacement>,
        Vec<Vec<crate::host::PixelRect>>,
    ) {
        (self.scene.placements.clone(), self.scene.regions.clone())
    }

    /// Whether a host draws any image of the frame.
    pub(crate) fn has_images(&self) -> bool {
        !self.scene.placements.is_empty()
    }

    /// Where the latest paint left the cursor.
    pub(crate) fn set_cursor(&mut self, cursor: Option<Cursor>) {
        if self.cursor != cursor {
            self.cursor = cursor;
            self.pending.cursor = true;
        }
    }

    /// Hold terminals' tokens until the host shows the frame they were painted into.
    #[cfg(feature = "terminal")]
    pub(crate) fn hold_tokens(&mut self, tokens: Vec<PresentedTerminal>) {
        self.pending.hold(tokens);
    }

    /// The frame to present, or `None` when a host that showed the last one shows this one. A
    /// frame handed out earlier and not answered for was not presented.
    pub(crate) fn frame(
        &mut self,
        cell_size: PixelSize,
        background: Option<Color>,
    ) -> Option<PresentationFrame<'_>> {
        if let Some(mut unanswered) = self.in_flight.take() {
            unanswered.merge(std::mem::take(&mut self.pending));
            self.pending = unanswered;
        }
        let frame = self.frame.as_mut()?;
        self.pending.damage.merge(std::mem::take(&mut frame.damage));
        if self.pending.is_empty() {
            return None;
        }
        self.generation += 1;
        let frame: &RetainedFrame = frame;
        #[cfg(test)]
        show(&mut self.shown, frame, &self.pending.damage);
        let changes = self.in_flight.insert(std::mem::take(&mut self.pending));
        Some(PresentationFrame {
            generation: self.generation,
            surfaces: vec![Surface::whole(
                CellGrid::new(&frame.cells, &frame.extras),
                changes.damage.as_damage(),
                ImageScene::new(&self.scene),
                changes.images,
                cell_size,
            )],
            cursor: self.cursor,
            background,
            cell_size,
        })
    }

    /// Take the host's answer for the frame of `generation`. An answer for any other is late: a
    /// newer frame took over what that one left. Returns what the answer releases.
    pub(crate) fn presented(&mut self, generation: u64, outcome: PresentOutcome) -> Released {
        if generation != self.generation {
            return Released::default();
        }
        let Some(mut changes) = self.in_flight.take() else {
            return Released::default();
        };
        let released = match outcome {
            PresentOutcome::Presented => {
                return Released {
                    #[cfg(feature = "terminal")]
                    tokens: changes.tokens,
                };
            }
            PresentOutcome::NotPresented => Released::default(),
            PresentOutcome::Lost => {
                changes.damage = DamageLog::Full;
                changes.cursor = true;
                changes.images = true;
                Released::default()
            }
        };
        changes.merge(std::mem::take(&mut self.pending));
        self.pending = changes;
        released
    }

    /// Drop the tokens of frames that were not shown, for a host that only ever gets out of that
    /// by having everything painted again, which stages them anew.
    #[cfg(feature = "terminal")]
    pub(crate) fn drop_tokens(&mut self) {
        self.pending.tokens.clear();
    }
}

/// What waited for a frame to be presented.
#[derive(Debug, Default)]
pub(crate) struct Released {
    #[cfg(feature = "terminal")]
    pub(crate) tokens: Vec<PresentedTerminal>,
}

/// Apply a frame's damage to what a host shows, and check that nothing else changed.
#[cfg(test)]
fn show(shown: &mut Option<RetainedFrame>, frame: &RetainedFrame, damage: &DamageLog) {
    let (Some(shown), DamageLog::Rows(rows)) = (shown.as_mut(), damage) else {
        *shown = Some(frame.clone());
        return;
    };
    let area = frame.cells.area;
    for row in rows {
        for column in row.columns.clone() {
            let position = (area.x + column, area.y + row.row);
            shown.cells[position] = frame.cells[position].clone();
        }
        let columns = row.columns.end - row.columns.start;
        let changed =
            ratatui::layout::Rect::new(area.x + row.columns.start, area.y + row.row, columns, 1);
        shown.extras.replace_area(changed, &frame.extras);
    }
    assert_eq!(*shown, *frame, "the damage left out a change: {damage:?}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn damage_never_splits_a_wide_glyph() {
        let frame = |text: &str| Buffer::with_lines([text]);
        for (old, new, columns) in [
            ("ab界c", "ab界d", 4..5),
            ("ab界c", "ab世c", 2..4),
            ("ab界c", "a界bc", 1..4),
            ("ab界c", "abxyc", 2..4),
            ("a界b界", "a界c界", 3..4),
        ] {
            let mut retained = RetainedFrame::from(frame(old));
            retained.damage = DamageLog::default();
            retained.replace(&frame(new), CellExtras::default());
            let damage = RowDamage { row: 0, columns };
            assert_eq!(
                retained.damage,
                DamageLog::Rows(vec![damage]),
                "{old} to {new}"
            );
        }
    }
}
