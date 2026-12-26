//! Pointer policy shared by the real runtime and headless tests.
use crate::app::mouse_dispatch::mouse_region_is_live;
use crate::core::node::{Node, NodeId, NodeKind, NodeTree, WidgetNode};
use crate::style::{PointerMode, PointerShape};

mod interactive;

pub(crate) fn has_pointer_target(node: &Node) -> bool {
    if node.pointer_shape.is_some() || node.kind.has_pointer_shape() || node.is_hoverable() {
        return true;
    }
    if node.is_interactive() && !node.is_click_through_mouse_region() {
        return true;
    }
    match node.kind {
        NodeKind::Input(_) | NodeKind::TextArea(_) => true,
        _ => has_terminal_pointer_target(node),
    }
}

/// Motion needed by explicit overrides and intrinsic pointers, independently of click targets.
pub(crate) fn has_explicit_pointer_target(node: &Node) -> bool {
    if node.pointer_shape.is_some() || node.kind.has_pointer_shape() {
        return true;
    }
    match &node.kind {
        NodeKind::Input(input) => input.accepts_pointer_text(),
        NodeKind::TextArea(area) => area.accepts_pointer_text(),
        _ => has_terminal_pointer_target(node),
    }
}

pub(crate) fn has_terminal_pointer_target(node: &Node) -> bool {
    #[cfg(feature = "terminal")]
    {
        matches!(&node.kind, NodeKind::Terminal(terminal) if terminal.scale == 1.0)
    }
    #[cfg(not(feature = "terminal"))]
    {
        let _ = node;
        false
    }
}

/// Apply capture before hover. Both native output and TestBackend use this policy.
pub(crate) fn interaction_pointer(
    tree: &NodeTree,
    mouse: &crate::app::interaction_state::MouseTrackingState,
    drag: &crate::app::interaction_state::DragState,
    mode: PointerMode,
) -> Option<PointerShape> {
    let held = match mode {
        PointerMode::Disabled | PointerMode::Terminal => None,
        PointerMode::Explicit | PointerMode::Interactive => held_pointer(tree, mouse, drag, mode),
    };
    held.unwrap_or_else(|| {
        let (x, y) = mouse.last_mouse.get()?;
        pointer_at(tree, x as i16, y as i16, mode)
    })
}

/// What a held gesture shows wherever the mouse travels, `None` when no gesture holds the pointer.
///
/// A gesture without a shape of its own still holds it, at the host default. Falling through to
/// hover would show whatever lies under the mouse, which is flicker when a drag moves its own
/// widget: the mouse leaves the handle with each event and is back on it after each layout.
fn held_pointer(
    tree: &NodeTree,
    mouse: &crate::app::interaction_state::MouseTrackingState,
    drag: &crate::app::interaction_state::DragState,
    mode: PointerMode,
) -> Option<Option<PointerShape>> {
    use crate::app::interaction_state::ActiveDrag;
    match &drag.active {
        ActiveDrag::Splitter(drag) => control_pointer(tree, drag.id, mode),
        ActiveDrag::TableResize { id, .. } => control_pointer(tree, *id, mode),
        ActiveDrag::Slider(drag) => control_pointer(tree, drag.id, mode),
        ActiveDrag::Progress(drag) => control_pointer(tree, drag.id, mode),
        ActiveDrag::Scrollbar(drag) => control_pointer(tree, drag.id, mode),
        ActiveDrag::DraggableTabBar(drag) if drag.started => {
            control_pointer(tree, drag.source_id, mode)
        }
        ActiveDrag::DragDrop(drag) if drag.started => control_pointer(tree, drag.source_id, mode),
        ActiveDrag::TextArea(drag) => selection_pointer(tree, drag.id),
        ActiveDrag::Input(drag) => selection_pointer(tree, drag.id),
        ActiveDrag::HexArea(drag) => selection_pointer(tree, drag.id),
        ActiveDrag::DocumentView(drag) => selection_pointer(tree, drag.id),
        #[cfg(feature = "terminal")]
        ActiveDrag::Terminal(drag) => selection_pointer(tree, drag.id),
        _ => mouse_region_pointer(tree, mouse, mode),
    }
}

fn control_pointer(tree: &NodeTree, id: NodeId, mode: PointerMode) -> Option<Option<PointerShape>> {
    let node = captured_node(tree, id)?;
    Some(
        captured_pointer(tree, id)
            .or((mode == PointerMode::Interactive).then(|| interactive_drag_shape(&node.kind))),
    )
}

/// A selection drag keeps the pointer its widget shows on hover, whichever widget it crosses.
fn selection_pointer(tree: &NodeTree, id: NodeId) -> Option<Option<PointerShape>> {
    let node = captured_node(tree, id)?;
    Some(
        tree.pointer_override(id)
            .or_else(|| intrinsic_pointer(node)),
    )
}

/// A started mouse-region drag belongs to the mouse, not to the region: once the region has left
/// the view the drag shows what it showed while the region was live.
fn mouse_region_pointer(
    tree: &NodeTree,
    mouse: &crate::app::interaction_state::MouseTrackingState,
    mode: PointerMode,
) -> Option<Option<PointerShape>> {
    let drag = mouse
        .mouse_region_drag
        .as_ref()
        .filter(|drag| drag.started)?;
    if mouse_region_is_live(tree, drag.node_id) {
        return control_pointer(tree, drag.node_id, mode);
    }
    Some(
        drag.target
            .pointer
            .or((mode == PointerMode::Interactive).then_some(PointerShape::Grabbing)),
    )
}

fn captured_node(tree: &NodeTree, id: NodeId) -> Option<&Node> {
    if !tree.is_valid(id) {
        return None;
    }
    let node = tree.node(id);
    if node.inert || node.portal_suppressed || node.kind.is_disabled() {
        return None;
    }
    Some(node)
}

fn interactive_drag_shape(kind: &NodeKind) -> PointerShape {
    match kind {
        NodeKind::Splitter(splitter) => match splitter.orientation {
            crate::widgets::Orientation::Horizontal => PointerShape::NsResize,
            crate::widgets::Orientation::Vertical => PointerShape::EwResize,
        },
        NodeKind::Slider(_) | NodeKind::Table(_) => PointerShape::EwResize,
        NodeKind::ProgressBar(_) => PointerShape::Pointer,
        _ => PointerShape::Grabbing,
    }
}

/// Resolve a hover with the same policy as captured/native output.
pub(crate) fn pointer_at(
    tree: &NodeTree,
    x: i16,
    y: i16,
    mode: PointerMode,
) -> Option<PointerShape> {
    match mode {
        PointerMode::Disabled => None,
        PointerMode::Terminal => terminal_request_at(tree, tree.pointer_target_at(x, y)?, x, y),
        PointerMode::Explicit => tree.pointer_shape_at(x, y),
        PointerMode::Interactive => tree
            .pointer_shape_at(x, y)
            .or_else(|| interactive::pointer_at(tree, tree.pointer_target_at(x, y)?, x, y)),
    }
}

fn terminal_request_at(tree: &NodeTree, hit: NodeId, x: i16, y: i16) -> Option<PointerShape> {
    #[cfg(feature = "terminal")]
    {
        let mut current = Some(hit);
        while let Some(id) = current {
            let node = tree.node(id);
            if let NodeKind::Terminal(terminal) = &node.kind
                && terminal.scale == 1.0
            {
                return crate::widgets::internal::terminal_mouse_content_rect(tree, id)
                    .filter(|rect| rect.contains(x, y))
                    .and_then(|_| {
                        terminal
                            .screen
                            .as_ref()
                            .map_or(terminal.pointer_shape, |screen| screen.pointer_shape())
                    });
            }
            current = node.parent;
        }
    }
    #[cfg(not(feature = "terminal"))]
    let _ = (tree, hit, x, y);
    None
}

/// Resolve a captured drag owner's explicit or widget-defined pointer.
pub(crate) fn captured_pointer(tree: &NodeTree, owner: NodeId) -> Option<PointerShape> {
    let node = captured_node(tree, owner)?;
    tree.pointer_override(owner)
        .or_else(|| node.kind.drag_pointer_shape())
}

pub(crate) fn automatic_pointer(
    tree: &NodeTree,
    hit: NodeId,
    x: i16,
    y: i16,
) -> Option<PointerShape> {
    #[cfg(not(feature = "terminal"))]
    let _ = (x, y);
    let mut current = Some(hit);
    while let Some(id) = current {
        let node = tree.node(id);
        #[cfg(feature = "terminal")]
        if let NodeKind::Terminal(terminal) = &node.kind
            && terminal.scale == 1.0
        {
            return crate::widgets::internal::terminal_mouse_content_rect(tree, id)
                .filter(|rect| rect.contains(x, y))
                .and_then(|_| terminal_pointer(terminal));
        }
        if node.kind.has_pointer_shape() {
            return node.kind.pointer_shape_at(x, y, node.rect);
        }
        if let Some(shape) = widget_pointer(node).filter(|_| shows_text_at(node, x, y)) {
            return Some(shape);
        }
        current = node.parent;
    }
    None
}

/// Whether a cell holds a text widget's text, rather than its border, gutter or scrollbar.
fn shows_text_at(node: &Node, x: i16, y: i16) -> bool {
    match &node.kind {
        NodeKind::Input(input) => input.pointer_text_rect(node.rect).contains(x, y),
        NodeKind::TextArea(area) => area.content_rect(node.rect).contains(x, y),
        _ => false,
    }
}

fn widget_pointer(node: &Node) -> Option<PointerShape> {
    match &node.kind {
        NodeKind::Input(input) if input.accepts_pointer_text() => Some(PointerShape::Text),
        NodeKind::TextArea(area) if area.accepts_pointer_text() => Some(PointerShape::Text),
        _ => None,
    }
}

/// The pointer a widget showing text selects with, ignoring which cell of it the mouse is over.
fn intrinsic_pointer(node: &Node) -> Option<PointerShape> {
    #[cfg(feature = "terminal")]
    if let NodeKind::Terminal(terminal) = &node.kind
        && terminal.scale == 1.0
    {
        return terminal_pointer(terminal);
    }
    widget_pointer(node)
}

#[cfg(feature = "terminal")]
fn terminal_pointer(terminal: &crate::widgets::internal::TerminalNode) -> Option<PointerShape> {
    use crate::widgets::MouseMode;
    if terminal.link_hover.is_some() {
        return Some(PointerShape::Pointer);
    }
    if let Some(shape) = terminal
        .screen
        .as_ref()
        .map_or(terminal.pointer_shape, |screen| screen.pointer_shape())
    {
        return Some(shape);
    }
    let mode = terminal
        .screen
        .as_ref()
        .map_or(terminal.mouse_mode, |screen| screen.mouse_mode());
    Some(if mode.mode == MouseMode::None {
        PointerShape::Text
    } else {
        PointerShape::Default
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::callback::Callback;
    use crate::core::event::{MouseButton, MouseEvent, MouseKind};
    use crate::layout::LayoutEngine;
    use crate::style::{Length, Rect};
    use crate::widgets::{Button, HStack, Input, MouseRegion, ProgressBar, Slider, Text, TextArea};
    use crate::{Element, IntoElement};

    fn tree(element: impl Into<Element>) -> NodeTree {
        let mut tree = NodeTree::new();
        LayoutEngine::reconcile_with_focus(
            &mut tree,
            &element.into(),
            Rect {
                x: 0,
                y: 0,
                w: 40,
                h: 8,
            },
            None,
        );
        tree
    }

    #[test]
    fn captured_widget_pointer_respects_ancestor_overrides_and_inert_sources() {
        use crate::widgets::{Splitter, VStack};
        let mut tree = tree(
            VStack::new()
                .child(
                    Splitter::vertical()
                        .handle_pointer_shape(PointerShape::EwResize)
                        .handle_active_pointer_shape(PointerShape::Grabbing)
                        .child(Text::new("left"))
                        .child(Text::new("right")),
                )
                .pointer_shape(PointerShape::Help),
        );
        let owner = tree
            .iter()
            .find(|node| matches!(node.kind, NodeKind::Splitter(_)))
            .unwrap()
            .id;
        assert_eq!(captured_pointer(&tree, owner), Some(PointerShape::Help));
        tree.node_mut(owner).inert = true;
        assert_eq!(captured_pointer(&tree, owner), None);
    }

    #[test]
    fn pointer_only_elements_do_not_acquire_click_handlers() {
        let tree = tree(Text::new("drag").pointer_shape(PointerShape::EwResize));
        assert_eq!(tree.pointer_shape_at(0, 0), Some(PointerShape::EwResize));
        assert!(tree.hit_test(0, 0).is_none());
        assert!(tree.has_pointer_targets());
    }

    #[test]
    fn deepest_explicit_override_wins_over_inherited_and_automatic_shapes() {
        let tree = tree(
            HStack::new()
                .child(Input::new("text").width(crate::Length::Px(10)))
                .child(Button::new("button").pointer_shape(PointerShape::Help))
                .pointer_shape(PointerShape::Grab),
        );
        assert_eq!(tree.pointer_shape_at(0, 0), Some(PointerShape::Grab));
        let button = tree
            .iter()
            .find(|node| node.pointer_shape == Some(PointerShape::Help))
            .unwrap();
        assert_eq!(
            tree.pointer_shape_at(button.rect.x, button.rect.y),
            Some(PointerShape::Help)
        );
    }

    #[test]
    fn the_text_pointer_covers_an_input_value_and_not_its_chrome() {
        use crate::callback::Callback;
        let editable = || {
            Input::new("value")
                .border(true)
                .prefix("> ")
                .suffix("%")
                .on_change(Callback::new(|_| {}))
                .width(crate::Length::Px(20))
        };
        let affixed = tree(HStack::new().child(editable()));
        // HStack centres the three-row field in the eight-row viewport.
        let row = |x| affixed.pointer_shape_at(x, 3);
        assert_eq!(affixed.pointer_shape_at(5, 2), None, "top border");
        assert_eq!(row(0), None, "left border");
        assert_eq!(row(1), None, "padding outside the prefix");
        assert_eq!(row(2), None, "prefix");
        assert_eq!(row(3), None, "prefix");
        assert_eq!(row(4), Some(PointerShape::Text), "first cell of the value");
        assert_eq!(row(16), Some(PointerShape::Text), "last cell of the value");
        assert_eq!(row(17), None, "suffix");
        assert_eq!(row(18), None, "padding outside the suffix");
        assert_eq!(row(19), None, "right border");

        // With no affix in the way, padding is part of the field.
        let plain = tree_of_plain_input();
        assert_eq!(plain.pointer_shape_at(0, 3), None, "left border");
        for x in [1, 2, 18] {
            assert_eq!(
                plain.pointer_shape_at(x, 3),
                Some(PointerShape::Text),
                "{x}"
            );
        }
        assert_eq!(plain.pointer_shape_at(19, 3), None, "right border");
    }

    fn tree_of_plain_input() -> NodeTree {
        tree(
            HStack::new().child(
                Input::new("value")
                    .border(true)
                    .read_only(true)
                    .width(crate::Length::Px(20)),
            ),
        )
    }

    #[test]
    fn the_text_pointer_needs_an_input_that_takes_the_press() {
        use crate::callback::Callback;
        let at_origin = |input: Input| tree(input.border(false)).pointer_shape_at(0, 0);
        assert_eq!(at_origin(Input::new("value")), None, "nothing handles it");
        assert_eq!(
            at_origin(Input::new("value").on_change(Callback::new(|_| {}))),
            Some(PointerShape::Text)
        );
        assert_eq!(
            at_origin(Input::new("value").read_only(true)),
            Some(PointerShape::Text),
            "read-only text can still be selected"
        );
        assert_eq!(
            at_origin(Input::new("value").read_only(true).disabled(true)),
            None
        );
    }

    #[test]
    fn the_text_pointer_covers_text_area_content_and_not_its_chrome() {
        use crate::callback::Callback;
        use crate::style::{ScrollbarConfig, ScrollbarVariant};
        use crate::widgets::TextArea;
        let long = "line\n".repeat(50);
        for (variant, scrollbar_x) in [
            (ScrollbarVariant::Integrated, 39),
            (ScrollbarVariant::Standalone, 38),
        ] {
            let area = TextArea::new(long.as_str())
                .border(true)
                .line_numbers(true)
                .scrollbar(true)
                .scrollbar_config(ScrollbarConfig {
                    variant,
                    ..ScrollbarConfig::default()
                })
                .on_change(Callback::new(|_| {}));
            let tree = tree(area);
            let node = tree
                .iter()
                .find(|node| matches!(node.kind, NodeKind::TextArea(_)));
            let NodeKind::TextArea(area) = &node.unwrap().kind else {
                unreachable!()
            };
            let text = area.content_rect(node.unwrap().rect);
            assert!(text.x > 1, "{variant:?}: the line numbers must take cells");
            let y = 3;
            let shape = |x, y| tree.pointer_shape_at(x, y);
            assert_eq!(shape(5, 0), None, "{variant:?}: top border");
            assert_eq!(shape(0, y), None, "{variant:?}: left border");
            assert_eq!(shape(text.x - 1, y), None, "{variant:?}: gutter");
            assert_eq!(
                shape(text.x, y),
                Some(PointerShape::Text),
                "{variant:?}: text"
            );
            assert_eq!(shape(scrollbar_x, y), None, "{variant:?}: scrollbar");
            assert_eq!(
                pointer_at(&tree, scrollbar_x, y, PointerMode::Interactive),
                Some(PointerShape::Pointer),
                "{variant:?}: interactive mode reaches the scrollbar hand"
            );
        }
    }

    #[test]
    fn tab_pointer_opt_in_excludes_dividers_and_unused_strip_space() {
        use crate::widgets::{Tab, Tabs};
        let tree = tree(
            Tabs::new()
                .tabs([
                    Tab::new("a").pointer_shape(PointerShape::Pointer),
                    Tab::new("b"),
                ])
                .divider('|'),
        );
        assert_eq!(tree.pointer_shape_at(1, 0), Some(PointerShape::Pointer));
        assert_eq!(tree.pointer_shape_at(3, 0), None);
        assert_eq!(tree.pointer_shape_at(5, 0), None);
        assert_eq!(tree.pointer_shape_at(20, 0), None);
        assert_eq!(tree.pointer_shape_at(1, 1), None);
    }

    #[test]
    fn focus_and_drag_regions_do_not_advertise_a_click_action() {
        let region = MouseRegion::new()
            .on_mouse_down(crate::Callback::new(|_| {}))
            .on_drag(crate::Callback::new(|_| {}))
            .child(Text::new("chrome"));
        assert_eq!(tree(region).pointer_shape_at(0, 0), None);
        let button = MouseRegion::new()
            .on_click(crate::Callback::new(|_| {}))
            .child(Text::new("open"));
        assert_eq!(tree(button.clone()).pointer_shape_at(0, 0), None);
        assert_eq!(
            tree(button.pointer_shape(PointerShape::Pointer)).pointer_shape_at(0, 0),
            Some(PointerShape::Pointer)
        );
    }

    #[cfg(feature = "terminal")]
    #[test]
    fn child_pointer_is_limited_to_terminal_content() {
        use crate::widgets::{Terminal, TerminalScreen};
        use std::{cell::RefCell, rc::Rc};
        let screen = Rc::new(RefCell::new(TerminalScreen::new(4, 20, 0)));
        screen.borrow_mut().process_bytes(b"\x1b]22;grab\x07");
        let tree = tree(Terminal::new().screen(screen).border(true).padding(1));
        assert_eq!(tree.pointer_shape_at(0, 0), None);
        assert_eq!(tree.pointer_shape_at(1, 1), None);
        assert_eq!(tree.pointer_shape_at(2, 2), Some(PointerShape::Grab));
        assert_eq!(tree.pointer_shape_at(39, 7), None);
    }

    /// A widget beside a neighbour with its own pointer, to drag from the first onto the second.
    struct DragSubject {
        mode: PointerMode,
        subject: fn() -> Element,
    }

    impl crate::Component for DragSubject {
        type State = ();
        type Message = ();
        type Properties = ();
        fn create_state(&self, _: &()) {}
        fn update(&mut self, _: (), _: &mut crate::Context<Self>) -> crate::Update {
            crate::Update::none()
        }
        fn init(&mut self, ctx: &mut crate::Context<Self>) -> crate::Update {
            ctx.set_pointer_mode(self.mode);
            crate::Update::none()
        }
        fn view(&self, _ctx: &crate::Context<Self>) -> Element {
            HStack::new()
                .child((self.subject)())
                .child(
                    Text::new("neighbour")
                        .width(Length::Flex(1))
                        .height(Length::Flex(1))
                        .pointer_shape(PointerShape::Help),
                )
                .into()
        }
    }

    #[test]
    fn a_held_gesture_keeps_its_pointer_over_a_neighbour_with_its_own() {
        fn slider() -> Slider {
            Slider::new(0.5)
                .width(Length::Px(20))
                .on_change(Callback::new(|_| {}))
        }
        fn progress() -> ProgressBar {
            ProgressBar::new(0.5)
                .draggable(true)
                .width(Length::Px(20))
                .on_change(Callback::new(|_| {}))
        }
        fn input() -> Element {
            Input::new("some text")
                .width(Length::Px(20))
                .on_change(Callback::new(|_| {}))
                .into()
        }
        fn text_area() -> Element {
            TextArea::new("some text")
                .width(Length::Px(20))
                .on_change(Callback::new(|_| {}))
                .into()
        }
        type Case = (
            &'static str,
            PointerMode,
            fn() -> Element,
            Option<PointerShape>,
        );
        let cases: [Case; 9] = [
            (
                "explicit slider override",
                PointerMode::Explicit,
                || slider().pointer_shape(PointerShape::Move),
                Some(PointerShape::Move),
            ),
            (
                "explicit plain slider",
                PointerMode::Explicit,
                || slider().into(),
                None,
            ),
            (
                "interactive slider",
                PointerMode::Interactive,
                || slider().into(),
                Some(PointerShape::EwResize),
            ),
            (
                "explicit progress override",
                PointerMode::Explicit,
                || progress().pointer_shape(PointerShape::Move),
                Some(PointerShape::Move),
            ),
            (
                "explicit plain progress",
                PointerMode::Explicit,
                || progress().into(),
                None,
            ),
            (
                "interactive progress",
                PointerMode::Interactive,
                || progress().into(),
                Some(PointerShape::Pointer),
            ),
            (
                "explicit input selection",
                PointerMode::Explicit,
                input,
                Some(PointerShape::Text),
            ),
            (
                "interactive input selection",
                PointerMode::Interactive,
                input,
                Some(PointerShape::Text),
            ),
            (
                "explicit text area selection",
                PointerMode::Explicit,
                text_area,
                Some(PointerShape::Text),
            ),
        ];
        let mouse = |x, kind| MouseEvent {
            x,
            y: 0,
            kind,
            mods: Default::default(),
        };
        for (case, mode, subject, held) in cases {
            let mut backend = crate::TestBackend::new(DragSubject { mode, subject });
            backend.set_viewport(Rect {
                x: 0,
                y: 0,
                w: 40,
                h: 1,
            });
            backend.render();
            // A text widget selects only once it has focus, which the first click gives it.
            for kind in [
                MouseKind::Down(MouseButton::Left),
                MouseKind::Up(MouseButton::Left),
            ] {
                backend.send_mouse(mouse(2, kind)).unwrap();
            }
            backend.render();
            backend
                .send_mouse(mouse(2, MouseKind::Down(MouseButton::Left)))
                .unwrap();
            backend
                .send_mouse(mouse(30, MouseKind::Drag(MouseButton::Left)))
                .unwrap();
            assert_eq!(backend.pointer_shape(), held, "{case}: over the neighbour");
            backend.render();
            assert_eq!(backend.pointer_shape(), held, "{case}: after layout");
            backend
                .send_mouse(mouse(30, MouseKind::Up(MouseButton::Left)))
                .unwrap();
            assert_eq!(
                backend.pointer_shape(),
                Some(PointerShape::Help),
                "{case}: the release returns the pointer to the neighbour"
            );
        }
    }

    #[test]
    fn masks_and_disabled_regions_do_not_override_a_child_pointer() {
        let tree = tree(
            MouseRegion::new()
                .disabled(true)
                .child(Input::new("text").border(false).read_only(true)),
        );
        assert_eq!(tree.pointer_shape_at(0, 0), Some(PointerShape::Text));
    }

    #[cfg(feature = "terminal")]
    #[test]
    fn hovered_terminal_uses_live_state_even_when_unfocused_and_without_a_cell_repaint() {
        use crate::widgets::{Terminal, TerminalScreen};
        use std::{cell::RefCell, rc::Rc};
        let left = Rc::new(RefCell::new(TerminalScreen::new(8, 20, 0)));
        let right = Rc::new(RefCell::new(TerminalScreen::new(8, 20, 0)));
        left.borrow_mut().process_bytes(b"\x1b]22;grab\x07");
        right.borrow_mut().process_bytes(b"\x1b]22;pointer\x07");
        let tree = tree(
            HStack::new()
                .child(
                    Terminal::new()
                        .screen(left.clone())
                        .width(crate::Length::Px(20)),
                )
                .child(
                    Terminal::new()
                        .screen(right.clone())
                        .width(crate::Length::Px(20)),
                ),
        );
        assert_eq!(tree.pointer_shape_at(1, 1), Some(PointerShape::Grab));
        assert_eq!(tree.pointer_shape_at(21, 1), Some(PointerShape::Pointer));
        right.borrow_mut().process_bytes(b"\x1b]22;\x07");
        assert_eq!(tree.pointer_shape_at(21, 1), Some(PointerShape::Text));
        right.borrow_mut().process_bytes(b"\x1b[?1000h");
        assert_eq!(tree.pointer_shape_at(21, 1), Some(PointerShape::Default));
    }

    #[test]
    fn interactive_mode_limits_hands_to_actionable_rows_and_controls() {
        use crate::widgets::{List, ListItem, VStack};
        let tree = tree(
            VStack::new()
                .gap(0)
                .child(
                    List::new()
                        .items([
                            ListItem::header("Heading"),
                            ListItem::new("Open"),
                            ListItem::spacer(),
                            ListItem::new("Unavailable").pointer_shape(PointerShape::Default),
                        ])
                        .height(crate::Length::Px(5))
                        .scrollbar(false)
                        .show_scroll_indicators(false)
                        .on_activate(crate::Callback::new(|_| {})),
                )
                .child(
                    Button::new("Disabled")
                        .disabled(true)
                        .on_click(crate::Callback::new(|_| {})),
                )
                .child(
                    MouseRegion::new()
                        .on_mouse_down(crate::Callback::new(|_| {}))
                        .child(Text::new("Focus only")),
                )
                .child(
                    MouseRegion::new()
                        .on_click(crate::Callback::new(|_| {}))
                        .child(Text::new("Action")),
                ),
        );
        for (y, expected) in [
            (0, None),
            (1, Some(PointerShape::Pointer)),
            (2, None),
            (3, Some(PointerShape::Default)),
            (4, None),
            (5, None),
            (6, None),
            (7, Some(PointerShape::Pointer)),
        ] {
            assert_eq!(
                pointer_at(&tree, 1, y, PointerMode::Interactive),
                expected,
                "row {y}"
            );
            assert_eq!(pointer_at(&tree, 1, y, PointerMode::Disabled), None);
            assert_eq!(pointer_at(&tree, 1, y, PointerMode::Terminal), None);
            assert_eq!(pointer_at(&tree, 1, y, PointerMode::Explicit), None);
        }
    }

    #[test]
    fn interactive_tabs_exclude_dividers_and_unused_strip() {
        use crate::widgets::{DraggableTab, DraggableTabBar};
        let tree = tree(
            DraggableTabBar::new()
                .tabs([DraggableTab::new("One"), DraggableTab::new("Two")])
                .show_close_buttons(false)
                .on_select(crate::Callback::new(|_| {})),
        );
        let node = tree
            .iter()
            .find(|node| matches!(node.kind, NodeKind::DraggableTabBar(_)))
            .unwrap();
        let NodeKind::DraggableTabBar(tabs) = &node.kind else {
            unreachable!()
        };
        let inner = node.rect.inner(tabs.border, tabs.padding);
        assert_eq!(
            pointer_at(&tree, inner.x, inner.y, PointerMode::Interactive),
            Some(PointerShape::Pointer)
        );
        assert_eq!(
            pointer_at(&tree, 39, inner.y, PointerMode::Interactive),
            None
        );
        let separator = (inner.x..inner.x + 20)
            .find(|&x| {
                crate::widgets::DraggableTabBar::hit_target_at_view_col(
                    &tabs.tabs,
                    &tabs.display_options(),
                    &tabs.viewport_options(inner.w as usize),
                    (x - inner.x) as usize,
                )
                .is_none()
            })
            .unwrap();
        assert_eq!(
            pointer_at(&tree, separator, inner.y, PointerMode::Interactive),
            None
        );
    }

    #[cfg(feature = "terminal")]
    #[test]
    fn preview_ignores_child_pointer_requests() {
        use crate::widgets::{Terminal, TerminalScreen};
        use std::{cell::RefCell, rc::Rc};
        let screen = Rc::new(RefCell::new(TerminalScreen::new(6, 38, 0)));
        screen.borrow_mut().process_bytes(b"\x1b]22;grab\x07");
        let preview = tree(Terminal::new().screen(screen).scale(0.5));
        for mode in [
            PointerMode::Terminal,
            PointerMode::Explicit,
            PointerMode::Interactive,
        ] {
            assert_eq!(pointer_at(&preview, 2, 2, mode), None);
        }
    }

    #[cfg(feature = "terminal")]
    #[test]
    fn pane_only_policy_ignores_chrome_and_observes_live_osc_requests() {
        use crate::widgets::{Terminal, TerminalScreen};
        use std::{cell::RefCell, rc::Rc};
        let screen = Rc::new(RefCell::new(TerminalScreen::new(6, 38, 0)));
        let tree = tree(
            Terminal::new()
                .screen(screen.clone())
                .border(true)
                .pointer_shape(PointerShape::Help),
        );
        assert_eq!(
            pointer_at(&tree, 2, 2, PointerMode::Terminal),
            None,
            "no synthetic terminal fallback in pane-only mode"
        );
        screen.borrow_mut().process_bytes(b"\x1b]22;grab\x07");
        assert_eq!(
            pointer_at(&tree, 2, 2, PointerMode::Terminal),
            Some(PointerShape::Grab)
        );
        assert_eq!(pointer_at(&tree, 0, 0, PointerMode::Terminal), None);
        assert_eq!(pointer_at(&tree, 2, 2, PointerMode::Disabled), None);
        assert_eq!(
            pointer_at(&tree, 2, 2, PointerMode::Interactive),
            Some(PointerShape::Help)
        );
        screen.borrow_mut().process_bytes(b"\x1b]22;\x07");
        assert_eq!(pointer_at(&tree, 2, 2, PointerMode::Terminal), None);
    }

    #[test]
    fn tab_capture_and_runtime_policy_switches_use_the_same_pointer_resolver() {
        use crate::core::event::{MouseButton, MouseEvent, MouseKind};
        use crate::prelude::*;
        struct App;
        impl Component for App {
            type State = PointerMode;
            type Message = PointerMode;
            type Properties = ();
            fn create_state(&self, _: &()) -> PointerMode {
                PointerMode::Interactive
            }
            fn update(&mut self, mode: PointerMode, ctx: &mut Context<Self>) -> Update {
                ctx.state = mode;
                ctx.set_pointer_mode(mode);
                Update::full()
            }
            fn init(&mut self, ctx: &mut Context<Self>) -> Update {
                ctx.set_pointer_mode(ctx.state);
                Update::none()
            }
            fn view(&self, _ctx: &Context<Self>) -> Element {
                VStack::new()
                    .gap(0)
                    .child(
                        DraggableTabBar::new()
                            .tabs([DraggableTab::new("One"), DraggableTab::new("Two")])
                            .show_close_buttons(false)
                            .height(Length::Px(1))
                            .on_select(crate::Callback::new(|_| {}))
                            .on_reorder(crate::Callback::new(|_| {})),
                    )
                    .child(Text::new("Blank").height(Length::Flex(1)))
                    .into()
            }
        }
        let mut backend = crate::TestBackend::new(App);
        backend.set_viewport(Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 8,
        });
        backend.render();
        let mouse = |x, y, kind| MouseEvent {
            x,
            y,
            kind,
            mods: Default::default(),
        };
        backend.send_mouse(mouse(1, 0, MouseKind::Moved)).unwrap();
        assert_eq!(backend.pointer_shape(), Some(PointerShape::Pointer));
        backend
            .send_mouse(mouse(1, 0, MouseKind::Down(MouseButton::Left)))
            .unwrap();
        backend
            .send_mouse(mouse(25, 4, MouseKind::Drag(MouseButton::Left)))
            .unwrap();
        assert_eq!(backend.pointer_shape(), Some(PointerShape::Grabbing));
        for mode in [
            PointerMode::Disabled,
            PointerMode::Terminal,
            PointerMode::Explicit,
        ] {
            backend.dispatch(mode).unwrap();
            assert_eq!(
                backend.pointer_shape(),
                None,
                "mode {mode:?} suppresses automatic drag feedback"
            );
        }
        backend.dispatch(PointerMode::Interactive).unwrap();
        assert_eq!(backend.pointer_shape(), Some(PointerShape::Grabbing));
        backend
            .send_mouse(mouse(25, 4, MouseKind::Up(MouseButton::Left)))
            .unwrap();
        assert_eq!(backend.pointer_shape(), None);
        backend.send_mouse(mouse(1, 0, MouseKind::Moved)).unwrap();
        assert_eq!(backend.pointer_shape(), Some(PointerShape::Pointer));
    }
}
