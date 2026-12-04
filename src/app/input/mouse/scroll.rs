//! Mouse scroll-wheel dispatch.
//!
//! The per-widget scroll handlers live in [`crate::app::input::handlers`]; this
//! module provides the thin dispatcher that hit-tests, classifies the target
//! node, and delegates to the appropriate handler while bubbling up the tree.

use crate::app::input::handlers::{self, ScrollableTag};
use crate::core::event::MouseEvent;
use crate::core::node::{NodeKind, NodeTree, ScrollbarAxis};
use crate::widgets::internal::{ScrollAction, scroll_action_from_mouse_n};

/// Handle scroll wheel events with a coalesced raw wheel-tick count.
pub(crate) fn handle_scroll_wheel_n(
    tree: &mut NodeTree,
    event: MouseEvent,
    scroll_ticks: usize,
    fallback_multiplier: u16,
) -> bool {
    let wheel = Wheel::notches(u16::try_from(scroll_ticks).unwrap_or(u16::MAX));
    scroll_wheel_n(tree, event, wheel, fallback_multiplier) != WheelScroll::None
}

/// How far the wheel turned.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Wheel {
    pub(crate) steps: u16,
    /// The steps are lines rather than notches, which are as many lines as their target says.
    pub(crate) lines: bool,
    /// Along the horizontal axis, whatever modifiers are held.
    pub(crate) horizontal: bool,
}

impl Wheel {
    pub(crate) fn notches(steps: u16) -> Self {
        Self {
            steps,
            lines: false,
            horizontal: false,
        }
    }
}

/// What a wheel event moved, which decides how much of the next frame has to be redone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WheelScroll {
    /// Nothing under the pointer scrolled.
    None,
    /// A terminal moved through its scrollback. It reads its rows when it paints and has no
    /// children to place, so a repaint shows the new offset.
    #[cfg(feature = "terminal")]
    Paint,
    /// Any other scrollable, whose newly visible children may need laying out.
    Layout,
}

/// [`handle_scroll_wheel_n`], reporting what scrolled rather than only whether something did.
pub(crate) fn scroll_wheel_n(
    tree: &mut NodeTree,
    mut event: MouseEvent,
    wheel: Wheel,
    fallback_multiplier: u16,
) -> WheelScroll {
    event.mods.shift |= wheel.horizontal;
    let Some(hit) = tree.wheel_test(event.x as i16, event.y as i16) else {
        return WheelScroll::None;
    };

    // A linked scrollbar passes the wheel to its view, along its own axis.
    let target = tree.scrolled_node(hit);
    let along_horizontal_bar = matches!(
        &tree.node(hit).kind,
        NodeKind::Scrollbar(scrollbar) if scrollbar.axis == ScrollbarAxis::Horizontal
    );
    let mut cur = Some(target);
    while let Some(id) = cur {
        if !tree.is_valid(id) {
            break;
        }

        // Classify without holding a mutable borrow.
        let tag = handlers::classify_scrollable(&tree.node(id).kind);
        let parent = tree.node(id).parent;

        // A plain wheel tick over a horizontal-only ScrollView or a horizontal linked
        // scrollbar pans the view instead of being discarded; `Shift` stays the explicit horizontal
        // override everywhere else.
        let remapped = !event.mods.shift
            && (handlers::scroll_view::wheel_remaps_to_horizontal(&tree.node(id).kind)
                || (along_horizontal_bar
                    && id == target
                    && matches!(
                        &tree.node(id).kind,
                        NodeKind::ScrollView(view) if view.scroll_wheel
                    )));
        let scroll_lines = if wheel.lines {
            usize::from(wheel.steps)
        } else {
            effective_scroll_lines(
                &tree.node(id).kind,
                usize::from(wheel.steps),
                fallback_multiplier,
                event.mods.shift || remapped,
            )
        };
        let Some(action) = scroll_action_from_mouse_n(event, scroll_lines) else {
            return WheelScroll::None;
        };
        let action = if remapped {
            to_horizontal_action(action)
        } else {
            action
        };

        // For TextArea scroll, whether the parent frame exposes a vertical integrated edge.
        let parent_integrated_v_edge = if tag == ScrollableTag::TextArea {
            tree.parent_frame_integrated_v_edge(id).unwrap_or(false)
        } else {
            false
        };

        let handled = match tag {
            ScrollableTag::List => handlers::list_table::handle_list_scroll(tree, id, action),
            ScrollableTag::Table => handlers::list_table::handle_table_scroll(tree, id, action),
            ScrollableTag::ScrollView if remapped => {
                handlers::scroll_view::handle_remapped_wheel_scroll(tree, id, action)
            }
            ScrollableTag::ScrollView => handlers::scroll_view::handle_scroll(tree, id, action),
            ScrollableTag::TextArea => {
                handlers::text_area::handle_scroll(tree, id, action, parent_integrated_v_edge)
            }
            ScrollableTag::HexArea => handlers::hex_area::handle_scroll(tree, id, action),
            #[cfg(feature = "terminal")]
            ScrollableTag::Terminal => handlers::terminal::handle_scroll(tree, id, action),
            ScrollableTag::DraggableTabBar => {
                handlers::tabs::handle_tab_bar_scroll(tree, id, action)
            }
            ScrollableTag::DocumentView => handlers::document_view::handle_scroll(tree, id, action),
            ScrollableTag::PanView if wheel.lines => {
                handlers::pan_view::handle_scroll_by(tree, id, action, (1, 1))
            }
            ScrollableTag::PanView => handlers::pan_view::handle_scroll(tree, id, action),
            ScrollableTag::NonScrollable => false,
        };

        if handled {
            #[cfg(feature = "terminal")]
            if tag == ScrollableTag::Terminal {
                return WheelScroll::Paint;
            }
            return WheelScroll::Layout;
        }

        cur = parent;
    }

    WheelScroll::None
}

/// Rewrite a vertical wheel action onto the horizontal axis.
fn to_horizontal_action(action: ScrollAction) -> ScrollAction {
    match action {
        ScrollAction::LineUp(lines) => ScrollAction::LineLeft(lines),
        ScrollAction::LineDown(lines) => ScrollAction::LineRight(lines),
        other => other,
    }
}

fn effective_scroll_lines(
    kind: &NodeKind,
    scroll_ticks: usize,
    fallback_multiplier: u16,
    horizontal: bool,
) -> usize {
    let multiplier = match kind {
        NodeKind::ScrollView(node) if horizontal => node
            .h_scroll_wheel_multiplier
            .or(node.scroll_wheel_multiplier)
            .unwrap_or(fallback_multiplier),
        NodeKind::ScrollView(node) => node.scroll_wheel_multiplier.unwrap_or(fallback_multiplier),
        NodeKind::TextArea(node) => node.scroll_wheel_multiplier.unwrap_or(fallback_multiplier),
        NodeKind::DocumentView(node) => node.scroll_wheel_multiplier.unwrap_or(fallback_multiplier),
        #[cfg(feature = "terminal")]
        NodeKind::Terminal(node) => node.scroll_wheel_multiplier.unwrap_or(fallback_multiplier),
        // PanView scales each tick by its own `key_step` instead, so the
        // dispatcher must hand it raw tick counts.
        NodeKind::PanView(_) => 1,
        _ => fallback_multiplier,
    };
    scroll_ticks.saturating_mul(usize::from(multiplier.max(1)))
}

#[cfg(test)]
mod tests {
    use super::handle_scroll_wheel_n;
    use crate::Length;
    use crate::core::element::IntoElement;
    use crate::core::event::{KeyMods, MouseEvent, MouseKind};
    use crate::core::node::{NodeId, NodeKind, NodeTree};
    use crate::layout::LayoutEngine;
    use crate::style::Rect;
    use crate::widgets::{HStack, ScrollAxis, ScrollView, Text, VStack};

    /// Vertical outer ScrollView wrapping a horizontal-only inner strip.
    fn nested_tree() -> NodeTree {
        let strip = ScrollView::new()
            .axis(ScrollAxis::Horizontal)
            .height(Length::Px(1))
            .child(
                HStack::new()
                    .child(Text::new("wide horizontal strip content that overflows"))
                    .height(Length::Px(1))
                    .width(Length::Auto)
                    .key("strip-row"),
            );

        let column = (0..20).fold(VStack::new().child(strip), |column, i| {
            column.child(
                Text::new(format!("row {i}"))
                    .height(Length::Px(1))
                    .key(format!("row-{i}")),
            )
        });

        let root: crate::Element = ScrollView::new().child(column).into();

        let mut tree = NodeTree::new();
        LayoutEngine::reconcile_with_focus(
            &mut tree,
            &root,
            Rect {
                x: 0,
                y: 0,
                w: 20,
                h: 8,
            },
            None,
        );
        tree
    }

    fn wheel_down(x: u16, y: u16) -> MouseEvent {
        MouseEvent {
            x,
            y,
            kind: MouseKind::ScrollDown,
            mods: KeyMods::default(),
        }
    }

    /// Depth-first ScrollView ids: `[0]` is the outer view, `[1]` the strip.
    fn scroll_views(tree: &NodeTree) -> Vec<NodeId> {
        fn walk(tree: &NodeTree, id: NodeId, out: &mut Vec<NodeId>) {
            if matches!(tree.node(id).kind, NodeKind::ScrollView(_)) {
                out.push(id);
            }
            for child in tree.node(id).children.clone() {
                walk(tree, child, out);
            }
        }
        let mut out = Vec::new();
        walk(tree, tree.root, &mut out);
        out
    }

    /// `(vertical offset, horizontal offset)` of the nth ScrollView.
    fn offsets(tree: &NodeTree, index: usize) -> (usize, usize) {
        let id = scroll_views(tree)[index];
        let NodeKind::ScrollView(sv) = &tree.node(id).kind else {
            panic!("expected scroll view");
        };
        (sv.offset, sv.h_offset)
    }

    #[test]
    fn wheel_passthrough_guard_keeps_clicks_and_hover_but_scrolls_the_lower_layer() {
        use crate::Callback;
        use crate::widgets::{MouseRegion, ZStack};
        for passthrough in [false, true] {
            let rows = (0..30).fold(VStack::new().gap(0), |column, i| {
                column.child(Text::new(format!("row {i}")).height(Length::Px(1)))
            });
            let root: crate::Element = ZStack::new()
                .child(ScrollView::new().child(rows))
                .child(
                    MouseRegion::new()
                        .wheel_passthrough(passthrough)
                        .capture_click(true)
                        .on_click(Callback::new(|_| {}))
                        .on_hover_change(Callback::new(|_| {}))
                        .child(Text::new("").width(Length::Flex(1)).height(Length::Flex(1))),
                )
                .into();
            let mut tree = NodeTree::new();
            LayoutEngine::reconcile_with_focus(
                &mut tree,
                &root,
                Rect {
                    x: 0,
                    y: 0,
                    w: 20,
                    h: 8,
                },
                None,
            );
            let hit = tree.hit_test(2, 2).unwrap();
            assert!(matches!(tree.node(hit).kind, NodeKind::MouseRegion(_)));
            let hover = tree.hover_test(2, 2).unwrap();
            assert_eq!(hit, hover);
            assert_eq!(
                handle_scroll_wheel_n(&mut tree, wheel_down(2, 2), 1, 1),
                passthrough
            );
            assert_eq!(offsets(&tree, 0).0 > 0, passthrough);
        }
    }

    const OUTER: usize = 0;
    const STRIP: usize = 1;

    #[test]
    fn plain_wheel_pans_horizontal_only_child() {
        let mut tree = nested_tree();
        assert!(handle_scroll_wheel_n(&mut tree, wheel_down(2, 0), 1, 1));

        let (_, h) = offsets(&tree, STRIP);
        assert!(h > 0, "inner strip should have panned right");
        assert_eq!(offsets(&tree, OUTER).0, 0, "outer must not scroll");
    }

    #[test]
    fn exhausted_horizontal_child_bubbles_to_vertical_ancestor() {
        let mut tree = nested_tree();

        // Drive the strip to its right edge.
        for _ in 0..200 {
            if !handle_scroll_wheel_n(&mut tree, wheel_down(2, 0), 1, 1) {
                break;
            }
            if offsets(&tree, OUTER).0 > 0 {
                break;
            }
        }

        let (outer, _) = offsets(&tree, OUTER);
        assert!(
            outer > 0,
            "wheel should bubble to the vertical ancestor once the strip is exhausted"
        );
    }
}
