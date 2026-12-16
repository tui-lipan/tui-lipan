//! Graph keyboard handler.

use crate::core::event::{KeyCode, KeyEvent};
use crate::core::node::{NodeId, NodeKind, NodeTree};
/// Handle keyboard input for a focused Graph node.
///
/// Arrow/Home/End keys move the graph's internal focused node when a navigation
/// target exists. Enter/Space activates the currently focused graph node.
pub(crate) fn handle_key(tree: &mut NodeTree, id: NodeId, key: KeyEvent) -> bool {
    match key.code {
        KeyCode::Up
        | KeyCode::Down
        | KeyCode::Left
        | KeyCode::Right
        | KeyCode::Home
        | KeyCode::End => handle_navigation_key(tree, id, key.code),
        KeyCode::Enter | KeyCode::Char(' ') => handle_activation_key(tree, id),
        _ => false,
    }
}

fn handle_navigation_key(tree: &mut NodeTree, id: NodeId, key: KeyCode) -> bool {
    let Some((target, event, on_node_focus)) = navigation_state(tree, id, key) else {
        return false;
    };

    let changed = {
        let NodeKind::Graph(graph) = &mut tree.node_mut(id).kind else {
            return false;
        };
        graph.set_focused_path(target.clone())
    };

    if !changed {
        return false;
    }

    if let (Some(cb), Some(event)) = (on_node_focus.as_ref(), event) {
        cb.emit(event);
    }

    super::diagram::reveal_focus(tree, id);

    true
}

fn navigation_state(
    tree: &NodeTree,
    id: NodeId,
    key: KeyCode,
) -> Option<(
    crate::widgets::GraphNodePath,
    Option<crate::widgets::GraphNodeEvent>,
    Option<crate::callback::Callback<crate::widgets::GraphNodeEvent>>,
)> {
    let NodeKind::Graph(graph) = &tree.node(id).kind else {
        return None;
    };

    let target = graph.navigation_target(key)?;
    let event = graph.event_for_path(&target);
    let on_node_focus = graph.on_node_focus.clone();
    Some((target, event, on_node_focus))
}

fn handle_activation_key(tree: &NodeTree, id: NodeId) -> bool {
    let NodeKind::Graph(graph) = &tree.node(id).kind else {
        return false;
    };

    let Some(cb) = graph.on_node_activate.clone() else {
        return false;
    };
    let Some(event) = graph.focused_event() else {
        return false;
    };

    cb.emit(event);
    true
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use crate::callback::Callback;
    use crate::core::event::{KeyCode, KeyEvent, KeyMods};
    use crate::core::node::{NodeKind, NodeTree};
    use crate::layout::LayoutEngine;
    use crate::style::{Length, Rect};
    use crate::widgets::{Graph, GraphDirection, GraphNode, GraphNodeEvent, PanEvent, PanView};

    use super::handle_key;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyMods::default())
    }

    fn reconcile_graph(graph: Graph) -> NodeTree {
        let root: crate::Element = graph.into();
        let mut tree = NodeTree::new();
        LayoutEngine::reconcile_with_focus(
            &mut tree,
            &root,
            Rect {
                x: 0,
                y: 0,
                w: 80,
                h: 24,
            },
            None,
        );
        tree
    }

    fn sample_tree() -> GraphNode {
        GraphNode::new("root").children([GraphNode::new("left"), GraphNode::new("right")])
    }

    fn recorder() -> (Rc<RefCell<Vec<GraphNodeEvent>>>, Callback<GraphNodeEvent>) {
        let events = Rc::new(RefCell::new(Vec::new()));
        let callback_events = Rc::clone(&events);
        (
            events,
            Callback::new(move |event| callback_events.borrow_mut().push(event)),
        )
    }

    fn pan_recorder() -> (Rc<RefCell<Vec<PanEvent>>>, Callback<PanEvent>) {
        let events = Rc::new(RefCell::new(Vec::new()));
        let callback_events = Rc::clone(&events);
        (
            events,
            Callback::new(move |event| callback_events.borrow_mut().push(event)),
        )
    }

    #[test]
    fn on_node_click_does_not_make_graph_focusable() {
        let (_events, cb) = recorder();
        let tree = reconcile_graph(Graph::new().root(sample_tree()).on_node_click(cb));

        assert!(!tree.node(tree.root).is_focusable());
    }

    #[test]
    fn on_node_activate_makes_graph_focusable_and_enter_activates_root() {
        let (events, cb) = recorder();
        let tree = reconcile_graph(Graph::new().root(sample_tree()).on_node_activate(cb));

        assert!(tree.node(tree.root).is_focusable());

        let mut tree = tree;
        let root = tree.root;
        assert!(handle_key(&mut tree, root, key(KeyCode::Enter)));
        let events = events.borrow();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].label.as_ref(), "root");
        assert!(events[0].path.segments().is_empty());
    }

    #[test]
    fn top_down_arrows_move_between_parent_child_and_siblings() {
        let (events, cb) = recorder();
        let mut tree = reconcile_graph(Graph::new().root(sample_tree()).on_node_focus(cb));
        let root = tree.root;

        assert!(handle_key(&mut tree, root, key(KeyCode::Down)));
        assert!(handle_key(&mut tree, root, key(KeyCode::Right)));
        assert!(handle_key(&mut tree, root, key(KeyCode::Up)));

        let events = events.borrow();
        assert_eq!(events.len(), 3);
        assert_eq!(events[0].path.segments(), &[0]);
        assert_eq!(events[0].label.as_ref(), "left");
        assert_eq!(events[1].path.segments(), &[1]);
        assert_eq!(events[1].label.as_ref(), "right");
        assert!(events[2].path.segments().is_empty());
        assert_eq!(events[2].label.as_ref(), "root");
    }

    #[test]
    fn left_right_arrows_move_between_parent_child_and_siblings() {
        let (events, cb) = recorder();
        let mut tree = reconcile_graph(
            Graph::new()
                .root(sample_tree())
                .direction(GraphDirection::LeftRight)
                .on_node_focus(cb),
        );
        let root = tree.root;

        assert!(handle_key(&mut tree, root, key(KeyCode::Right)));
        assert!(handle_key(&mut tree, root, key(KeyCode::Down)));
        assert!(handle_key(&mut tree, root, key(KeyCode::Left)));

        let events = events.borrow();
        assert_eq!(events.len(), 3);
        assert_eq!(events[0].path.segments(), &[0]);
        assert_eq!(events[1].path.segments(), &[1]);
        assert!(events[2].path.segments().is_empty());
    }

    #[test]
    fn graph_navigation_pans_nearest_pan_view_to_focused_node() {
        let (events, cb) = pan_recorder();
        let graph = Graph::new()
            .root(GraphNode::new("root").child(GraphNode::new("far child")))
            .direction(GraphDirection::LeftRight)
            .gap_x(12)
            .node_border(false)
            .focusable(true);
        let root: crate::Element = PanView::new()
            .child(graph)
            .width(Length::Px(10))
            .height(Length::Px(5))
            .clamp(false)
            .center_content(false)
            .on_pan(cb)
            .into();
        let mut tree = NodeTree::new();
        LayoutEngine::reconcile_with_focus(
            &mut tree,
            &root,
            Rect {
                x: 0,
                y: 0,
                w: 10,
                h: 5,
            },
            None,
        );
        let pan_id = tree.root;
        let graph_id = tree.node(pan_id).children[0];

        assert!(handle_key(&mut tree, graph_id, key(KeyCode::Right)));

        let NodeKind::PanView(pan) = &tree.node(pan_id).kind else {
            panic!("expected pan view");
        };
        let offset_x = pan.offset_x;
        assert!(offset_x > 0);
        assert_eq!(events.borrow().len(), 1);
        assert_eq!(events.borrow()[0].x, offset_x);
        assert_eq!(i32::from(tree.node(graph_id).rect.x), -offset_x);
    }

    #[test]
    fn activation_uses_keyboard_focused_node() {
        let (events, cb) = recorder();
        let mut tree = reconcile_graph(Graph::new().root(sample_tree()).on_node_activate(cb));
        let root = tree.root;

        assert!(handle_key(&mut tree, root, key(KeyCode::Down)));
        assert!(handle_key(&mut tree, root, key(KeyCode::Char(' '))));

        let events = events.borrow();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].path.segments(), &[0]);
        assert_eq!(events[0].label.as_ref(), "left");
    }

    #[test]
    fn boundary_navigation_is_unhandled() {
        let mut tree = reconcile_graph(Graph::new().root(sample_tree()).focusable(true));
        let root = tree.root;

        assert!(!handle_key(&mut tree, root, key(KeyCode::Up)));
        let NodeKind::Graph(graph) = &tree.node(root).kind else {
            panic!("expected graph");
        };
        assert!(graph.focused_event().is_some());
    }
}
