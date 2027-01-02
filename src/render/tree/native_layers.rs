//! A frame can be only partly visible on the base surface. Validate its
//! shape against the cells of its own layer, then clip the replacements to
//! the cells that survived composition and use their final colors.
use std::cell::RefCell;

use crate::core::node::{NodeId, NodeTree};
use crate::host::{CellGrid, CellRef, NativePrimitive, NativeRect};
use crate::render::common::{BufferSnapshot, snapshot_buffer_rect, to_cell_color};
use crate::style::{Color, Rect};
use crate::{CellMask, EffectCell, EffectContext, EffectPrepareContext, PreparedCellEffect};

#[derive(Default)]
pub(super) struct Layers {
    overlays: Vec<Rect>,
    base: Option<BufferSnapshot>,
    blends: Vec<Blend>,
    unchanged: Vec<NodeId>,
}

struct Blend {
    id: NodeId,
    selection: Selection,
    content: BufferSnapshot,
    backdrop: BufferSnapshot,
}

enum Selection {
    Mask {
        ctx: EffectPrepareContext,
        mask: CellMask,
        prepared: Option<Box<dyn PreparedCellEffect>>,
    },
    Crossfade {
        incoming: bool,
    },
}

pub(super) fn crossfade(
    id: NodeId,
    opacity: f32,
    content: BufferSnapshot,
    backdrop: BufferSnapshot,
) {
    PAINT.with_borrow_mut(|layers| {
        if let Some(layers) = layers {
            layers.blends.push(Blend {
                id,
                selection: Selection::Crossfade {
                    incoming: opacity >= 0.5,
                },
                content,
                backdrop,
            });
        }
    });
}

// Like preedit, this scratch belongs to just one hosted paint. A nested
// host restores the caller's scratch, including on an early return.
thread_local! {
    static PAINT: RefCell<Option<Layers>> = const { RefCell::new(None) };
}

pub(crate) struct NativePaint(Option<Layers>);

impl NativePaint {
    pub(crate) fn begin(enabled: bool) -> Self {
        Self(PAINT.replace(enabled.then(Layers::default)))
    }
}

impl Drop for NativePaint {
    fn drop(&mut self) {
        PAINT.replace(self.0.take());
    }
}

pub(super) fn take() -> Layers {
    PAINT.take().unwrap_or_default()
}

pub(super) fn recording() -> bool {
    PAINT.with_borrow(|slot| slot.as_ref().is_some_and(|l| l.overlays.is_empty()))
}

pub(super) fn overlay(f: &mut crate::render::Frame<'_>, viewport: Rect, area: Rect) {
    PAINT.with_borrow_mut(|layers| {
        let Some(layers) = layers else { return };
        if layers.overlays.is_empty() {
            layers.base = snapshot_buffer_rect(f, viewport, None);
        }
        layers.overlays.push(area);
    })
}

pub(super) struct Reveal {
    pub(super) ctx: EffectPrepareContext,
    pub(super) mask: Option<CellMask>,
}

impl Reveal {
    pub(super) fn finish(
        self,
        f: &mut crate::render::Frame<'_>,
        id: NodeId,
        content: BufferSnapshot,
        backdrop: Option<BufferSnapshot>,
        prepared: Option<Box<dyn PreparedCellEffect>>,
    ) {
        PAINT.with_borrow_mut(|layers| {
            let Some(layers) = layers else { return };
            if let (Some(mask), Some(backdrop)) = (self.mask, backdrop) {
                layers.blends.push(Blend {
                    id,
                    selection: Selection::Mask {
                        ctx: self.ctx,
                        mask,
                        prepared,
                    },
                    content,
                    backdrop,
                });
            } else {
                // A timed reveal can finish on a paint-only tick. Until the next
                // reconcile the scope remains in the tree, but does nothing.
                let buf = f.buffer_mut();
                if content
                    .rect()
                    .positions()
                    .enumerate()
                    .all(|(i, pos)| buf.cell(pos) == Some(content.cell(i)))
                {
                    layers.unchanged.push(id);
                }
            }
        })
    }
}

impl Layers {
    pub(super) fn supports(&self, id: NodeId) -> bool {
        self.unchanged.contains(&id) || self.blends.iter().any(|blend| blend.id == id)
    }

    pub(super) fn flattened(&self) -> bool {
        !self.overlays.is_empty()
    }

    pub(super) fn source(&self, tree: &NodeTree, id: NodeId) -> Source<'_> {
        let mut source = Source {
            layers: self,
            masks: Vec::new(),
        };
        for blend in &self.blends {
            let inside = tree.is_descendant(blend.id, id);
            if inside || tree.cmp_tree_order(id, blend.id).is_lt() {
                source.masks.push((blend, inside));
            }
        }
        source
    }
}

pub(super) struct Source<'a> {
    pub(super) layers: &'a Layers,
    masks: Vec<(&'a Blend, bool)>,
}

impl<'a> Source<'a> {
    pub(super) fn cell(&self, grid: CellGrid<'a>, x: u16, y: u16) -> Option<CellRef<'a>> {
        self.masks
            .iter()
            .find_map(|(blend, inside)| {
                let layer = if *inside {
                    &blend.content
                } else {
                    &blend.backdrop
                };
                layer.cell_at(x, y)
            })
            .or_else(|| self.layers.base.as_ref()?.cell_at(x, y))
            .map(CellRef::from_cell)
            .or_else(|| grid.cell(x, y))
    }

    fn visible(&self, x: u16, y: u16) -> bool {
        let pos = (x, y).into();
        let (x, y) = (x as i16, y as i16);
        !self.layers.overlays.iter().any(|r| r.contains(x, y))
            && self.masks.iter().all(|(blend, inside)| {
                if !blend.content.rect().contains(pos) {
                    return true;
                }
                match &blend.selection {
                    Selection::Mask { ctx, mask, .. } => {
                        let r = ctx.bounds;
                        mask.test_scope_local(x.saturating_sub(r.x), y.saturating_sub(r.y))
                            == *inside
                    }
                    // Different glyphs are disambiguated by the final grid below.
                    // For identical glyphs (especially blank caps), match the
                    // handoff in composite_opacity_over_underlay exactly once.
                    Selection::Crossfade { incoming } => {
                        incoming == inside
                            || blend.content.cell_at(pos.x, pos.y).map(|c| c.symbol())
                                != blend.backdrop.cell_at(pos.x, pos.y).map(|c| c.symbol())
                    }
                }
            })
    }

    // A native inset or rounded corner shows the parent where the grid
    // has only the pane or title cell. Apply the same wipe to that exposed
    // background on either side of the mask, never to the label's ink.
    fn background(&self, x: u16, y: u16, fill: Color, paper: Color, bg: Color) -> Color {
        let mut color = fill;
        for (blend, _) in &self.masks {
            let Selection::Mask { ctx, prepared, .. } = &blend.selection else {
                continue;
            };
            if !blend.content.rect().contains((x, y).into()) {
                continue;
            }
            if fill == paper {
                return bg;
            }
            if let Some(effect) = prepared {
                let at = EffectContext::new(x as i16, y as i16, ctx.bounds)
                    .with_elapsed(ctx.elapsed)
                    .with_phase(ctx.phase)
                    .with_terminal_bg(ctx.terminal_bg);
                let mut cell = EffectCell::default();
                cell.set_bg(to_cell_color(color));
                let under = cell.clone();
                effect.apply_with_backdrop(&mut cell, &under, &at);
                color = cell.bg().into();
            }
        }
        color
    }

    pub(super) fn composite(
        &self,
        grid: CellGrid<'_>,
        cw: f32,
        ch: f32,
        ops: &mut Vec<NativePrimitive>,
        start: usize,
    ) {
        if start == ops.len() || (self.masks.is_empty() && !self.layers.flattened()) {
            return;
        }
        let original = ops.split_off(start);
        for op in original {
            // Inline labels keep their grid glyphs. In particular a clipped
            // label must never lift an entire row through a covering dialog.
            let area = match &op {
                NativePrimitive::Accent { rect, clip, .. }
                | NativePrimitive::Box {
                    rect,
                    clip,
                    replace: Some(_),
                    ..
                } => rect.intersection(*clip),
                NativePrimitive::Box { clip, .. } | NativePrimitive::Mask { clip, .. } => *clip,
                _ => continue,
            };
            let first = ops.len();
            for y in (area.y / ch).floor() as u16..((area.y + area.height) / ch).ceil() as u16 {
                for x in (area.x / cw).floor() as u16..((area.x + area.width) / cw).ceil() as u16 {
                    if !self.visible(x, y) {
                        continue;
                    }
                    let Some(before) = self.cell(grid, x, y) else {
                        continue;
                    };
                    let Some(after) = grid.cell(x, y) else {
                        continue;
                    };
                    if before.symbol() != after.symbol() || after.modifiers().hidden {
                        continue;
                    }
                    let cell = NativeRect::new(f32::from(x) * cw, f32::from(y) * ch, cw, ch);
                    let mut part = op.clone();
                    recolor(&mut part, before, after, |fill, paper, bg| {
                        self.background(x, y, fill, paper, bg)
                    });
                    let next = area.intersection(cell);
                    if let Some(previous) = ops[first..].last_mut()
                        && extend(previous, &mut part, next)
                    {
                        continue;
                    }
                    *clip(&mut part) = next;
                    ops.push(part);
                }
            }
        }
    }
}

fn recolor(
    part: &mut NativePrimitive,
    before: CellRef<'_>,
    after: CellRef<'_>,
    background: impl FnOnce(Color, Color, Color) -> Color,
) {
    let (ink, paper) = super::native_widgets::colors(before);
    let (fg, bg) = super::native_widgets::colors(after);
    match part {
        // The rectangular fill beneath a rounded edge restores its parent.
        // A padded cell can have that same color as its unused foreground.
        NativePrimitive::Box {
            rect,
            clip,
            radius: 0.,
            stroke: None,
            replace: None,
            fill,
        } if rect == clip => *fill = background(*fill, paper, bg),
        NativePrimitive::Box { fill, stroke, .. } => {
            if *fill == paper {
                *fill = bg;
            } else if *fill == ink {
                *fill = fg;
            }
            if let Some((color, _)) = stroke
                && *color == ink
            {
                *color = fg;
            }
        }
        NativePrimitive::Accent { fill, .. } if *fill == ink => *fill = fg,
        _ => {}
    }
}

// Long straight edges stay one command until visibility or color changes.
fn extend(previous: &mut NativePrimitive, part: &mut NativePrimitive, next: NativeRect) -> bool {
    let last = *clip(previous);
    *clip(part) = last;
    if previous != part {
        return false;
    }
    if last.y == next.y && last.height == next.height && last.x + last.width == next.x {
        clip(previous).width += next.width;
        return true;
    }
    if last.x == next.x && last.width == next.width && last.y + last.height == next.y {
        clip(previous).height += next.height;
        return true;
    }
    false
}

fn clip(op: &mut NativePrimitive) -> &mut NativeRect {
    match op {
        NativePrimitive::Box { clip, .. }
        | NativePrimitive::Accent { clip, .. }
        | NativePrimitive::Mask { clip, .. }
        | NativePrimitive::Label { clip, .. }
        | NativePrimitive::Text { clip, .. }
        | NativePrimitive::Contour { clip, .. } => clip,
    }
}
