//! Hardware-cursor placement for the widgets that own a caret.

use std::cell::Cell as StdCell;

use crate::render::layout::Position;

use crate::core::node::{NodeId, NodeTree};

thread_local! {
    static DEFERRED: StdCell<bool> = const { StdCell::new(false) };
    static SURFACE_ORIGIN: StdCell<Option<(i32, i32)>> = const { StdCell::new(None) };
    static SLIDE: StdCell<(i32, i32)> = const { StdCell::new((0, 0)) };
    static PLACED_SLIDE: StdCell<(i32, i32)> = const { StdCell::new((0, 0)) };
}

/// While alive, carets placed are being carried `(dx, dy)` cells from where they rest by an
/// overlay's entry or exit slide.
pub(crate) struct CaretSlide {
    previous: (i32, i32),
}

pub(crate) fn push_caret_slide(dx: i32, dy: i32) -> CaretSlide {
    CaretSlide {
        previous: SLIDE.replace((dx, dy)),
    }
}

impl Drop for CaretSlide {
    fn drop(&mut self) {
        SLIDE.set(self.previous);
    }
}

/// Where `caret`, placed during the paint that just ran, comes to rest once the slide carrying
/// it ends. Call [`forget_caret_slide`] before the paint.
pub(crate) fn caret_settles_at(caret: Position) -> Position {
    let (dx, dy) = PLACED_SLIDE.get();
    let settle = |at: u16, by: i32| (i32::from(at) - by).clamp(0, i32::from(u16::MAX)) as u16;
    Position::new(settle(caret.x, dx), settle(caret.y, dy))
}

pub(crate) fn forget_caret_slide() {
    PLACED_SLIDE.set((0, 0));
}

/// While alive, [`CursorPlacement::place`] translates surface-local cell coordinates by `(dx, dy)`
/// back into layout screen coordinates before running [`caret_occluded`].
pub(crate) struct SurfaceCaretOrigin {
    previous: Option<(i32, i32)>,
}

pub(crate) fn push_surface_caret_origin(dx: i32, dy: i32) -> SurfaceCaretOrigin {
    SurfaceCaretOrigin {
        previous: SURFACE_ORIGIN.replace(Some((dx, dy))),
    }
}

impl Drop for SurfaceCaretOrigin {
    fn drop(&mut self) {
        SURFACE_ORIGIN.set(self.previous);
    }
}

/// While alive, placements only record where the caret goes and leave the frame's cursor unset,
/// so whoever draws decides afterwards whether the host shows it. The cursor trail needs this:
/// a frame it draws the caret into must never tell the host to show the caret, not even for a
/// moment before hiding it again, because a terminal that renders partway through a frame (an
/// outer multiplexer, one without synchronized output) would show it.
pub(crate) struct DeferredCaret {
    previous: bool,
}

pub(crate) fn defer_host_caret() -> DeferredCaret {
    DeferredCaret {
        previous: DEFERRED.replace(true),
    }
}

impl Drop for DeferredCaret {
    fn drop(&mut self) {
        DEFERRED.set(self.previous);
    }
}

/// Where a focused widget asks the host terminal to put its caret.
///
/// The caret is the terminal's own cursor rather than a cell in the frame buffer, so nothing
/// painted afterwards can cover it: a floating pane, a popover, or any later sibling drawn over the
/// focused widget would still have the caret blinking on top of it. Placement therefore asks the
/// tree what sits topmost at the caret cell and withholds the cursor unless that is the requesting
/// widget itself.
pub(crate) struct CursorPlacement<'a> {
    sink: Option<&'a StdCell<Option<Position>>>,
    owner: Option<(&'a NodeTree, NodeId)>,
}

impl<'a> CursorPlacement<'a> {
    /// Placement for a real node: records the position for the runner and honors occlusion.
    pub(crate) fn tracked(
        sink: &'a StdCell<Option<Position>>,
        tree: &'a NodeTree,
        owner: NodeId,
    ) -> Self {
        Self {
            sink: Some(sink),
            owner: Some((tree, owner)),
        }
    }

    /// Placement with no tree behind it, for renderers exercised outside a node tree.
    #[cfg(test)]
    pub(crate) fn untracked() -> Self {
        Self {
            sink: None,
            owner: None,
        }
    }

    /// Put the caret at `position` unless something above the requesting widget covers that cell.
    pub(crate) fn place(&self, f: &mut crate::render::Frame<'_>, position: Position) {
        if self.occluded(position) {
            return;
        }
        if !DEFERRED.get() {
            f.set_cursor_position(position);
        }
        if let Some(sink) = self.sink {
            sink.set(Some(position));
            PLACED_SLIDE.set(SLIDE.get());
        }
    }

    /// Whether the cell at `position` is drawn over by something outside the owner's own chain.
    fn occluded(&self, position: Position) -> bool {
        let check_pos = match SURFACE_ORIGIN.get() {
            Some((dx, dy)) => {
                let sx = i32::from(position.x).saturating_add(dx);
                let sy = i32::from(position.y).saturating_add(dy);
                if sx < 0 || sy < 0 || sx > i32::from(u16::MAX) || sy > i32::from(u16::MAX) {
                    return false;
                }
                Position::new(sx as u16, sy as u16)
            }
            None => position,
        };
        self.owner
            .is_some_and(|(tree, owner)| caret_occluded(tree, owner, check_pos))
    }
}

/// Whether `position` belongs to a layer drawn over `owner` rather than to `owner` itself.
///
/// The runner needs this too: on the incremental-scroll fast path it places the caret from widget
/// state without running the renderers at all.
pub(crate) fn caret_occluded(tree: &NodeTree, owner: NodeId, position: Position) -> bool {
    let (Ok(x), Ok(y)) = (i16::try_from(position.x), i16::try_from(position.y)) else {
        return false;
    };
    if overlay_painted_above(tree, owner, x, y) {
        return true;
    }
    // `hit_test` walks children back to front, so it answers with the topmost interactive node at
    // that cell - the node a click there would reach. Anything neither containing nor contained by
    // the owner is a separate layer sitting on top of it.
    //
    // Interactivity is the limit of what this can see: a decorative layer painted over the caret is
    // not a hit-test target, so the caret still shows through it. That keeps the failure safe (a
    // caret too many, never one missing) and needs no per-widget notion of which cells a paint
    // actually covers.
    tree.hit_test(x, y)
        .is_some_and(|top| !tree.is_descendant(owner, top) && !tree.is_descendant(top, owner))
}

/// Whether an overlay painted after `owner`'s own layer covers `(x, y)`.
///
/// Overlays are painted in `overlay_roots` order, over the base tree, so any overlay after the one
/// holding `owner` (or any overlay at all, for a base-tree owner) draws over its cells. This catches
/// layers `hit_test` cannot see: a toast is not a pointer target unless it is clickable, yet it
/// still paints over the caret.
fn overlay_painted_above(tree: &NodeTree, owner: NodeId, x: i16, y: i16) -> bool {
    let roots = tree.overlay_roots();
    let above = roots
        .iter()
        .rposition(|root| tree.is_descendant(root.id, owner))
        .map_or(0, |index| index + 1);
    roots[above..].iter().any(|root| {
        if !tree.is_valid(root.id) {
            return false;
        }
        // Match the painter: a moving or sliding overlay (a toast) draws at its visual offset.
        crate::backend::ratatui_backend::render::overlay_paint_offset(tree, root)
            .apply_to_rect(tree.node(root.id).rect)
            .contains(x, y)
    })
}
