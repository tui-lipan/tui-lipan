//! Keyboard pickup keeps focus on the source. It doesn't capture a pointer or
//! collapse the source slot, so the list of possible destinations stays stable.
use std::sync::Arc;

use crate::app::input::drag::{drag_drop_target_is_compatible, emit_drop_target_leave};
use crate::app::interaction_state::DragState;
use crate::callback::Callback;
use crate::core::event::{KeyCode, KeyEvent, KeyEventKind};
use crate::core::node::{NodeId, NodeKind, NodeTree};
use crate::style::Rect;
use crate::widgets::{
    DragCancelEvent, DragOverEvent, DragPayload, DragStartEvent, DragStartedEvent, DropEvent,
    DropInsertion, FocusScope,
};

pub(crate) struct KeyboardDrag {
    source: NodeId,
    checked_epoch: u32,
    target: Option<NodeId>,
    insertion: DropInsertion,
    group: Option<Arc<str>>,
    payload: Arc<dyn DragPayload>,
    cancel: Option<Callback<DragCancelEvent>>,
}

fn center(rect: Rect) -> (u16, u16) {
    let mid = |origin: i16, extent: u16| (i32::from(origin) + i32::from(extent / 2)).max(0) as u16;
    (mid(rect.x, rect.w), mid(rect.y, rect.h))
}

pub(crate) fn pickup(
    tree: &mut NodeTree,
    drag: &mut DragState,
    focused: Option<NodeId>,
    key: KeyEvent,
) -> bool {
    if !(key.is(KeyCode::Enter) || key.is(KeyCode::Char(' ')))
        || drag.is_active()
        || drag.keyboard.is_some()
    {
        return false;
    }
    let Some(id) = focused.filter(|id| tree.is_valid(*id)) else {
        return false;
    };
    let node = tree.node_mut(id);
    if !node.is_focusable() || node.rect.is_empty() {
        return false;
    }
    let NodeKind::DragSource(source) = &mut node.kind else {
        return false;
    };
    if key.kind == KeyEventKind::Repeat {
        return true;
    }
    let (x, y) = center(node.rect);
    let (from_local_x, from_local_y) = node.rect.local_point(x, y);
    let event = DragStartEvent {
        x,
        y,
        from_x: x,
        from_y: y,
        from_local_x,
        from_local_y,
    };
    let Some(payload) = source.on_drag_start.as_ref().and_then(|start| start(event)) else {
        return false;
    };
    let payload = payload.into_arc();
    source.keyboard_dragging = true;
    if let Some(cb) = &source.on_drag_started {
        cb.emit(DragStartedEvent {
            x,
            y,
            payload: payload.clone(),
        });
    }
    let mut session = KeyboardDrag {
        source: id,
        target: None,
        insertion: DropInsertion::Before,
        group: source.drag_group.clone(),
        payload,
        cancel: source.on_drag_cancel.clone(),
        checked_epoch: tree.epoch(),
    };
    let targets = session.targets(tree);
    let initial = targets
        .iter()
        .rev()
        .find(|&&candidate| tree.is_descendant(candidate, id))
        .or_else(|| targets.first())
        .copied();
    session.select(tree, initial, DropInsertion::Before);
    drag.keyboard = Some(session);
    true
}

impl KeyboardDrag {
    fn source_valid(&self, tree: &NodeTree, focused: Option<NodeId>) -> bool {
        focused == Some(self.source)
            && tree.is_valid(self.source)
            && tree.node(self.source).is_focusable()
            && matches!(&tree.node(self.source).kind, NodeKind::DragSource(s) if s.keyboard_dragging && s.drag_group == self.group)
    }

    /// Walk visual tree order inside the same overlay and focus scope. Exclude
    /// clipped descendants and inert previews before asking user predicates.
    fn targets(&self, tree: &NodeTree) -> Vec<NodeId> {
        let root = tree
            .overlay_roots()
            .iter()
            .rev()
            .find(|overlay| tree.is_descendant(overlay.id, self.source))
            .map_or(tree.root, |overlay| overlay.id);
        let mut scope = self.source;
        while scope != root && tree.node(scope).focus_scope() != FocusScope::Contain {
            let Some(parent) = tree.node(scope).parent else {
                break;
            };
            scope = parent;
        }
        let mut targets = Vec::new();
        let mut stack = vec![(scope, tree.node(scope).rect)];
        while let Some((id, clip)) = stack.pop() {
            let node = tree.node(id);
            let visible = clip.intersection(&node.rect);
            if visible.is_empty()
                || node.inert
                || node.portal_suppressed
                || matches!(node.kind, NodeKind::Portal(_))
                || (id != scope
                    && matches!(
                        node.focus_scope(),
                        FocusScope::Exclude | FocusScope::Contain
                    ))
            {
                continue;
            }
            if matches!(&node.kind, NodeKind::DropTarget(t) if t.on_drop.is_some())
                && drag_drop_target_is_compatible(
                    tree,
                    id,
                    self.group.as_ref(),
                    self.payload.as_ref(),
                )
            {
                targets.push(id);
            }
            stack.extend(node.children.iter().rev().map(|&child| (child, visible)));
        }
        targets
    }

    fn leave(&mut self, tree: &mut NodeTree) {
        if let Some(id) = self.target.take()
            && tree.is_valid(id)
            && let NodeKind::DropTarget(target) = &mut tree.node_mut(id).kind
        {
            target.keyboard_insertion = None;
            emit_drop_target_leave(tree, id, &self.payload);
        }
    }

    fn select(&mut self, tree: &mut NodeTree, next: Option<NodeId>, insertion: DropInsertion) {
        if self.target == next && self.insertion == insertion {
            return;
        }
        if self.target != next {
            self.leave(tree);
        }
        self.target = next;
        self.insertion = insertion;
        let Some(id) = next.filter(|id| tree.is_valid(*id)) else {
            return;
        };
        let node = tree.node_mut(id);
        let NodeKind::DropTarget(target) = &mut node.kind else {
            return;
        };
        target.keyboard_insertion = Some(insertion);
        if let Some(cb) = &target.on_drag_over {
            let rect = node.rect;
            let (x, y) = center(rect);
            let (local_x, local_y) = rect.local_point(x, y);
            cb.emit(DragOverEvent {
                x,
                y,
                local_x,
                local_y,
                local_width: rect.w,
                local_height: rect.h,
                keyboard_insertion: Some(insertion),
                payload: self.payload.clone(),
            });
        }
    }

    fn finish(mut self, tree: &mut NodeTree, commit: bool) {
        if tree.is_valid(self.source)
            && let NodeKind::DragSource(source) = &mut tree.node_mut(self.source).kind
        {
            source.keyboard_dragging = false;
        }
        if commit
            && let Some(id) = self.target
            && self.targets(tree).contains(&id)
            && let NodeKind::DropTarget(target) = &tree.node(id).kind
            && let Some(cb) = &target.on_drop
        {
            let rect = tree.node(id).rect;
            let (x, y) = center(rect);
            let (local_x, local_y) = rect.local_point(x, y);
            cb.emit(DropEvent {
                x,
                y,
                local_x,
                local_y,
                local_width: rect.w,
                local_height: rect.h,
                keyboard_insertion: Some(self.insertion),
                payload: self.payload.clone(),
            });
            self.leave(tree);
        } else {
            self.leave(tree);
            if let Some(cb) = self.cancel {
                cb.emit(DragCancelEvent {
                    payload: self.payload,
                });
            }
        }
    }
}

impl DragState {
    pub(crate) fn cancel_keyboard_drag(&mut self, tree: &mut NodeTree) -> bool {
        let Some(session) = self.keyboard.take() else {
            return false;
        };
        session.finish(tree, false);
        true
    }

    pub(crate) fn reconcile_keyboard_drag(&mut self, tree: &mut NodeTree, focused: Option<NodeId>) {
        if let Some(session) = &mut self.keyboard {
            if !session.source_valid(tree, focused) {
                self.cancel_keyboard_drag(tree);
            } else if session.checked_epoch != tree.epoch() {
                // Focus notifications also run after pointer motion. Recheck
                // destinations only when the layout or widget model changed.
                session.checked_epoch = tree.epoch();
                if let Some(id) = session.target
                    && !session.targets(tree).contains(&id)
                {
                    session.leave(tree);
                }
            }
        }
    }

    /// An active drag takes Escape before a surrounding modal. Tab cancels and
    /// continues through ordinary traversal.
    pub(crate) fn handle_keyboard_drag(
        &mut self,
        tree: &mut NodeTree,
        focused: Option<NodeId>,
        key: KeyEvent,
    ) -> bool {
        let Some(mut session) = self.keyboard.take() else {
            return false;
        };
        if !session.source_valid(tree, focused)
            || matches!(key.code, KeyCode::Tab | KeyCode::BackTab)
        {
            session.finish(tree, false);
            return false;
        }
        let mut handled = key.mods.is_empty();
        if handled {
            match key.code {
                KeyCode::Esc => {
                    session.finish(tree, false);
                    return true;
                }
                KeyCode::Enter | KeyCode::Char(' ') if key.kind == KeyEventKind::Press => {
                    session.finish(tree, true);
                    return true;
                }
                KeyCode::Enter | KeyCode::Char(' ') => {}
                KeyCode::Left | KeyCode::Right | KeyCode::Up | KeyCode::Down => {
                    let targets = session.targets(tree);
                    let prev = matches!(key.code, KeyCode::Left | KeyCode::Up);
                    let index = targets.iter().position(|id| Some(*id) == session.target);
                    let next = if prev {
                        index
                            .and_then(|i| i.checked_sub(1))
                            .and_then(|i| targets.get(i))
                            .or_else(|| targets.last())
                    } else {
                        index
                            .and_then(|i| targets.get(i + 1))
                            .or_else(|| targets.first())
                    };
                    session.select(tree, next.copied(), session.insertion);
                }
                KeyCode::Home | KeyCode::End => {
                    let side = if key.code == KeyCode::Home {
                        DropInsertion::Before
                    } else {
                        DropInsertion::After
                    };
                    session.select(tree, session.target, side);
                }
                _ => handled = false,
            }
        }
        self.keyboard = Some(session);
        handled
    }
}
