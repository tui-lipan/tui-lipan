//! Present a connected app inside the same rectangle as its terminal. The PTY stays
//! painted underneath so a disconnect or a size mismatch needs no repaint from the app.
use std::sync::Arc;

use super::{Cursor, NodeId, PixelPoint, PixelRect, PixelSize, Presentation, Rect, Surface};
use crate::automation::{SemanticNodeId, SemanticTree};
use crate::core::event::{MouseButton, MouseEvent, MouseKind};
use crate::core::node::{NodeKind, NodeTree};
use crate::host::{
    HostEvent, HostPointer, HostPointerKind, HostSemanticAction, PaneFrame, PaneFrameHandle,
    PreparedPane,
};
use crate::render::tree::native_pane_rect;

mod drops;

#[derive(Default)]
pub(super) struct Panes {
    drops: drops::Drops,
    visible: Vec<Pane>,
    next_id: u64,
}

struct Pane {
    node: NodeId,
    namespace: u64,
    frame: Arc<PaneFrame>,
    route: PaneFrameHandle,
    prepared: PreparedPane,
    transforms: Vec<crate::style::ColorTransform>,
    placement: Placement,
    dirty: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Placement {
    rect: Rect,
    visible: Rect,
    origin: PixelPoint,
    clip: PixelRect,
    cell: PixelSize,
    caret: bool,
    native_disabled: bool,
    paragraphs: bool,
}

impl Drop for Pane {
    fn drop(&mut self) {
        self.route.set_visible(false);
    }
}

impl Presentation {
    // Use the last composed snapshot, never a pending update to the handle.
    pub(crate) fn pane_semantics(&self, tree: &mut SemanticTree) {
        self.project_panes(tree, None);
    }

    fn project_panes(
        &self,
        tree: &mut SemanticTree,
        target: Option<SemanticNodeId>,
    ) -> Option<(&Pane, SemanticNodeId)> {
        let mut found = None;
        for pane in &self.panes.visible {
            if pane.route.accessibility && !pane.frame.outline().is_empty() {
                let mut record = |id, source| {
                    if Some(id) == target {
                        found = Some((pane, source));
                    }
                };
                tree.attach_pane(
                    pane.node,
                    pane.namespace,
                    pane.placement.rect,
                    pane.placement.visible,
                    pane.frame.outline(),
                    (pane.route.can_send_actions() && pane.frame.action_generation().is_some())
                        .then_some(&mut record),
                );
            }
        }
        found
    }

    pub(crate) fn send_pane_action(
        &self,
        tree: &NodeTree,
        mut semantic: SemanticTree,
        mut action: HostSemanticAction,
    ) -> Option<NodeId> {
        let (pane, source) = self.project_panes(&mut semantic, Some(action.target))?;
        let terminal = pane.node;
        if !tree.can_take_focus(terminal) || !tree.overlay_roots().is_empty() {
            return None;
        }
        let NodeKind::Terminal(term) = &tree.node(terminal).kind else {
            return None;
        };
        let route = term.pane_frame.as_ref()?;
        if !route.same_route(&pane.route)
            || !route.can_send_actions()
            || !Arc::ptr_eq(&route.snapshot(), &pane.frame)
        {
            return None;
        }
        action.target = source;
        action.pane_generation = pane.frame.action_generation();
        if !crate::automation::PaneNode::allows(pane.frame.outline(), &action) {
            return None;
        }
        route
            .send(HostEvent::SemanticAction(action))
            .then_some(terminal)
    }

    /// Clear hover as the pointer crosses a native application's clip.
    pub(crate) fn leave_other_panes(&self, x: u16, y: u16) {
        for pane in &self.panes.visible {
            let p = pane.placement;
            let x = i64::from(x) * i64::from(p.cell.width) - i64::from(p.clip.x);
            let y = i64::from(y) * i64::from(p.cell.height) - i64::from(p.clip.y);
            if x < 0 || y < 0 || x >= i64::from(p.clip.width) || y >= i64::from(p.clip.height) {
                pane.route.leave();
            }
        }
    }

    /// Keep a drag with the pane that accepted its press, even across a
    /// divider or the window edge. Right presses have their own menu routing.
    pub(crate) fn grab_pointer(
        &self,
        mouse: MouseEvent,
        sub: Option<(u16, u16)>,
        outside: bool,
        text_hit: Option<crate::host::TextHit>,
    ) -> bool {
        let (button, kind) = match mouse.kind {
            MouseKind::Drag(button) => (button, HostPointerKind::Drag(button)),
            MouseKind::Up(button) => (button, HostPointerKind::Up(button)),
            _ => return false,
        };
        if button == MouseButton::Right {
            return false;
        }
        let Some(pane) = self.panes.visible.iter().find(|p| p.route.grabs(button)) else {
            return false;
        };
        let p = pane.placement;
        let axis = |cell: u16, offset: u16, size: u32, origin: i32, clip: i32, len: u32| {
            let at = i64::from(cell) * i64::from(size) + i64::from(offset);
            let edge = at.clamp(i64::from(clip), i64::from(clip) + i64::from(len) - 1);
            let local = edge - i64::from(origin);
            (
                (local / i64::from(size)) as u16,
                (local % i64::from(size)) as u16,
                at != edge,
            )
        };
        let (sx, sy) = sub.unwrap_or_default();
        let (col, sx, ox) = axis(
            mouse.x,
            sx,
            p.cell.width,
            p.origin.x,
            p.clip.x,
            p.clip.width,
        );
        let (row, sy, oy) = axis(
            mouse.y,
            sy,
            p.cell.height,
            p.origin.y,
            p.clip.y,
            p.clip.height,
        );
        let mut pointer = HostPointer::new(kind, col, row);
        pointer.sub_cell = sub.map(|_| (sx, sy));
        pointer.modifiers = mouse.mods;
        pointer.outside = outside || ox || oy;
        if !pointer.outside {
            pointer.text_hit = text_hit.map(|hit| hit.in_pane(mouse.y, row));
        }
        let sent = pane.route.send(HostEvent::Pointer(pointer));
        if pointer.outside && matches!(kind, HostPointerKind::Up(_)) {
            pane.route.leave();
        }
        sent
    }

    pub(crate) fn cancel_composition(&self) {
        for pane in &self.panes.visible {
            pane.route.end_composition();
        }
    }

    pub(crate) fn send_composition(&self, focused: Option<NodeId>, event: &HostEvent) -> bool {
        self.panes
            .visible
            .iter()
            .any(|pane| Some(pane.node) == focused && pane.route.send(event.clone()))
    }

    pub(crate) fn sync_panes(
        &mut self,
        tree: &NodeTree,
        focused: Option<NodeId>,
        cell: PixelSize,
        limit: usize,
        composing: bool,
        paragraphs: bool,
    ) {
        let panes = &mut self.panes;
        // A host overlay may have merged into the base layer. Never cover it.
        if limit <= 1 || self.frame.is_none() || !tree.overlay_roots().is_empty() {
            self.pending.structure |= !panes.visible.is_empty();
            panes.visible.clear();
            return;
        }
        let Some(frame) = &self.frame else { return };
        let area = frame.area();
        let viewport = Rect {
            x: 0,
            y: 0,
            w: area.width,
            h: area.height,
        };
        let mut available = limit.saturating_sub(1 + self.overlays.len());
        let mut previous = std::mem::take(&mut panes.visible);
        for node in tree.iter() {
            let NodeKind::Terminal(term) = &node.kind else {
                continue;
            };
            let Some(route) = &term.pane_frame else {
                continue;
            };
            if (composing && focused == Some(node.id))
                || term.scale != 1.0
                || term.selection.is_some()
                || term.scrollback_offset != 0
                || !term.decorations.is_empty()
                || term.cursor_position_override.is_some()
                || term.link_hover.is_some()
            {
                continue;
            }
            let Some((rect, clip, transforms)) = native_pane_rect(tree, node.id, viewport) else {
                continue;
            };
            let frame = route.snapshot();
            if frame.size() != (rect.w, rect.h) || frame.layer_count() > available {
                continue;
            }
            available -= frame.layer_count();
            let origin = |r: Rect| PixelPoint {
                x: i32::from(r.x).saturating_mul(cell.width as i32),
                y: i32::from(r.y).saturating_mul(cell.height as i32),
            };
            let placement = Placement {
                rect,
                visible: clip,
                origin: origin(rect),
                clip: PixelRect {
                    x: origin(clip).x,
                    y: origin(clip).y,
                    width: u32::from(clip.w).saturating_mul(cell.width),
                    height: u32::from(clip.h).saturating_mul(cell.height),
                },
                cell,
                caret: focused == Some(node.id) && term.show_cursor_requested,
                native_disabled: self.native_disabled,
                paragraphs,
            };
            if let Some(index) = previous
                .iter()
                .position(|p| p.node == node.id && p.route.same_route(route))
            {
                let mut pane = previous.swap_remove(index);
                // The connection can outlive host policies captured by on_input,
                // e.g. when synchronized typing is toggled on this pane.
                if !route.drag_and_drop || !frame.accepts_direct_drops() {
                    panes.drops.revoke(pane.namespace);
                    pane.route.leave_drop();
                }
                self.pending.structure |= pane.route.accessibility != route.accessibility
                    || pane.route.can_send_actions() != route.can_send_actions();
                pane.route.clone_from(route);
                if !Arc::ptr_eq(&pane.frame, &frame)
                    || pane.placement.cell != cell
                    || pane.transforms != transforms
                {
                    pane.frame = frame.clone();
                    pane.prepared = frame.prepare(cell, &transforms);
                    pane.transforms = transforms;
                    pane.dirty = true;
                    self.pending.structure = true;
                }
                if focused != Some(node.id) {
                    pane.route.end_composition();
                }
                pane.dirty |= pane.placement != placement;
                self.pending.structure |= pane.dirty;
                pane.placement = placement;
                panes.visible.push(pane);
            } else {
                panes.next_id += 1;
                self.pending.structure = true;
                panes.visible.push(Pane {
                    node: node.id,
                    namespace: panes.next_id,
                    dirty: true,
                    frame: frame.clone(),
                    route: route.clone(),
                    prepared: frame.prepare(cell, &transforms),
                    transforms,
                    placement,
                });
            }
        }
        self.pending.structure |= !previous.is_empty();
    }
}

impl Panes {
    pub(super) fn presented(&mut self, outcome: super::PresentOutcome) {
        for pane in &mut self.visible {
            match outcome {
                super::PresentOutcome::Lost => {
                    pane.dirty = true;
                    pane.route.set_visible(false);
                }
                super::PresentOutcome::Presented => {
                    pane.dirty = false;
                    pane.route.set_visible(true);
                }
                _ => {}
            }
        }
    }

    pub(super) fn compose<'a>(
        &'a self,
        surfaces: &mut Vec<Surface<'a>>,
        mut cursor: Option<Cursor>,
    ) -> Option<Cursor> {
        for pane in &self.visible {
            let p = pane.placement;
            let mut layers = pane
                .prepared
                .surfaces(p.origin, p.clip, p.cell, pane.namespace);
            if layers.is_empty() {
                continue;
            }
            if !p.paragraphs {
                for layer in &mut layers {
                    layer.paragraphs = &[];
                }
            }
            if !pane.dirty {
                for layer in &mut layers {
                    layer.damage = crate::host::Damage::Rows(&[]);
                    layer.images_changed = false;
                }
            }
            surfaces.extend(layers);
            if p.caret {
                cursor = pane.prepared.cursor(pane.namespace);
            }
        }
        cursor
    }
}
