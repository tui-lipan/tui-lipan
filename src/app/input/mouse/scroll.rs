//! Mouse scroll-wheel dispatch.
//!
//! The per-widget scroll handlers live in [`crate::app::input::handlers`]; this
//! module provides the thin dispatcher that hit-tests, classifies the target
//! node, and delegates to the appropriate handler while bubbling up the tree.

use crate::app::input::handlers::{self, ScrollableTag};
use crate::core::event::{KeyMods, MouseEvent, MouseKind};
use crate::core::node::{NodeId, NodeKind, NodeTree, ScrollbarAxis};
use crate::widgets::internal::{ScrollAction, scroll_action_from_mouse_n};

/// Fractional line remainder carried across discrete wheel events when the app-wide
/// discrete scroll multiplier is non-integer (for example `0.5` or `1.5`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct DiscreteScrollLeft {
    key: Option<DiscreteScrollKey>,
    remainder: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DiscreteScrollKey {
    node: NodeId,
    horizontal: bool,
    modifiers: KeyMods,
    multiplier_bits: u32,
}

impl DiscreteScrollLeft {
    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }

    fn preview(&self, key: DiscreteScrollKey, signed_delta: f64) -> (usize, f64) {
        if !signed_delta.is_finite() {
            return (0, 0.0);
        }
        let mut left = if self.key == Some(key) {
            self.remainder
        } else {
            0.0
        };
        if left * signed_delta < 0.0 {
            left = 0.0;
        }
        let sum = left + signed_delta;
        let whole = sum.trunc();
        (whole.abs() as usize, sum - whole)
    }

    fn commit(&mut self, key: DiscreteScrollKey, remainder: f64) {
        self.key = Some(key);
        self.remainder = remainder;
    }
}

/// Handle scroll wheel events with a coalesced raw wheel-tick count.
pub(crate) fn handle_scroll_wheel_n(
    tree: &mut NodeTree,
    event: MouseEvent,
    scroll_ticks: usize,
    fallback_multiplier: f32,
    discrete_left: Option<&mut DiscreteScrollLeft>,
) -> bool {
    let wheel = Wheel::notches(u16::try_from(scroll_ticks).unwrap_or(u16::MAX));
    scroll_wheel_n(tree, event, wheel, fallback_multiplier, discrete_left) != WheelScroll::None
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
    Paint(NodeId),
    /// Any other scrollable, whose newly visible children may need laying out.
    Layout(NodeId),
}

/// [`handle_scroll_wheel_n`], reporting what scrolled rather than only whether something did.
pub(crate) fn scroll_wheel_n(
    tree: &mut NodeTree,
    mut event: MouseEvent,
    wheel: Wheel,
    fallback_multiplier: f32,
    mut discrete_left: Option<&mut DiscreteScrollLeft>,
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
        if tag == ScrollableTag::NonScrollable {
            cur = parent;
            continue;
        }

        // A plain wheel tick over a horizontal-only ScrollView or a horizontal linked
        // scrollbar pans the view instead of being discarded; `Shift` stays the explicit horizontal
        // override everywhere else.
        let remapped = !event.mods.shift
            && (handlers::scroll_view::wheel_remaps_to_horizontal(&tree.node(id).kind)
                || (along_horizontal_bar
                    && id == target
                    && match &tree.node(id).kind {
                        NodeKind::ScrollView(view) => view.scroll_wheel,
                        NodeKind::TextArea(area) => area.scroll_wheel,
                        NodeKind::DocumentView(doc) => doc.scroll_wheel,
                        _ => false,
                    }));
        let horizontal = event.mods.shift || remapped;
        // For TextArea scroll, whether the parent frame exposes a vertical integrated edge.
        let parent_integrated_v_edge = if tag == ScrollableTag::TextArea {
            tree.parent_frame_integrated_v_edge(id).unwrap_or(false)
        } else {
            false
        };
        let (scroll_lines, pending_commit) = if wheel.lines {
            (usize::from(wheel.steps), None)
        } else {
            match effective_scroll_multiplier(&tree.node(id).kind, fallback_multiplier, horizontal)
            {
                EffectiveMultiplier::Integer(multiplier) => (
                    usize::from(wheel.steps).saturating_mul(usize::from(multiplier)),
                    None,
                ),
                EffectiveMultiplier::Fractional(multiplier) => {
                    let sign = match event.kind {
                        MouseKind::ScrollUp => 1.0,
                        MouseKind::ScrollDown => -1.0,
                        _ => return WheelScroll::None,
                    };
                    let key = DiscreteScrollKey {
                        node: id,
                        horizontal,
                        modifiers: event.mods,
                        multiplier_bits: multiplier.to_bits(),
                    };
                    let signed_delta = sign * f64::from(wheel.steps) * f64::from(multiplier);
                    let (lines, next_rem) = match discrete_left.as_deref() {
                        Some(left) => left.preview(key, signed_delta),
                        None => {
                            let whole = signed_delta.trunc();
                            (whole.abs() as usize, signed_delta - whole)
                        }
                    };
                    if lines == 0 {
                        let Some(probe_action) = scroll_action_from_mouse_n(event, 1) else {
                            return WheelScroll::None;
                        };
                        let probe_action = if remapped {
                            to_horizontal_action(probe_action)
                        } else {
                            probe_action
                        };
                        if node_can_scroll(
                            tree,
                            id,
                            tag,
                            remapped,
                            wheel.lines,
                            probe_action,
                            parent_integrated_v_edge,
                        ) {
                            if let Some(left) = discrete_left.as_deref_mut() {
                                left.commit(key, next_rem);
                            }
                            return WheelScroll::None;
                        }
                        cur = parent;
                        continue;
                    }
                    (lines, Some((key, next_rem)))
                }
            }
        };
        let Some(action) = scroll_action_from_mouse_n(event, scroll_lines) else {
            return WheelScroll::None;
        };
        let action = if remapped {
            to_horizontal_action(action)
        } else {
            action
        };

        let handled = match tag {
            ScrollableTag::List => handlers::list_table::handle_list_scroll(tree, id, action),
            ScrollableTag::Table => handlers::list_table::handle_table_scroll(tree, id, action),
            ScrollableTag::ScrollView if remapped => {
                handlers::scroll_view::handle_remapped_wheel_scroll(tree, id, action)
            }
            ScrollableTag::ScrollView => handlers::scroll_view::handle_scroll(tree, id, action),
            ScrollableTag::TextArea => {
                let NodeKind::TextArea(ta) = &tree.node(id).kind else {
                    unreachable!()
                };
                (ta.dispatch.handle_scroll)(tree, id, action, parent_integrated_v_edge)
            }
            ScrollableTag::HexArea => {
                let NodeKind::HexArea(hex) = &tree.node(id).kind else {
                    unreachable!()
                };
                (hex.dispatch.handle_scroll)(tree, id, action)
            }
            #[cfg(feature = "terminal")]
            ScrollableTag::Terminal => handlers::terminal::handle_scroll(tree, id, action),
            ScrollableTag::DraggableTabBar => {
                let NodeKind::DraggableTabBar(bar) = &tree.node(id).kind else {
                    unreachable!()
                };
                (bar.dispatch.handle_scroll)(tree, id, action)
            }
            ScrollableTag::DocumentView => handlers::document_view::handle_scroll(tree, id, action),
            ScrollableTag::PanView if wheel.lines => {
                handlers::pan_view::handle_scroll_by(tree, id, action, (1, 1))
            }
            ScrollableTag::PanView => handlers::pan_view::handle_scroll(tree, id, action),
            ScrollableTag::NonScrollable => false,
        };

        if handled {
            if let (Some((key, next_rem)), Some(left)) =
                (pending_commit, discrete_left.as_deref_mut())
            {
                left.commit(key, next_rem);
            }
            #[cfg(feature = "terminal")]
            if tag == ScrollableTag::Terminal {
                return WheelScroll::Paint(id);
            }
            return WheelScroll::Layout(id);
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

enum EffectiveMultiplier {
    Integer(u16),
    Fractional(f32),
}

fn effective_scroll_multiplier(
    kind: &NodeKind,
    fallback_multiplier: f32,
    horizontal: bool,
) -> EffectiveMultiplier {
    let widget_override = match kind {
        NodeKind::ScrollView(node) if horizontal => node
            .h_scroll_wheel_multiplier
            .or(node.scroll_wheel_multiplier),
        NodeKind::ScrollView(node) => node.scroll_wheel_multiplier,
        NodeKind::TextArea(node) => node.scroll_wheel_multiplier,
        NodeKind::DocumentView(node) => node.scroll_wheel_multiplier,
        #[cfg(feature = "terminal")]
        NodeKind::Terminal(node) => node.scroll_wheel_multiplier,
        // PanView scales each tick by its own `key_step` instead, so the
        // dispatcher must hand it raw tick counts.
        NodeKind::PanView(_) => Some(1),
        _ => None,
    };
    if let Some(multiplier) = widget_override {
        return EffectiveMultiplier::Integer(multiplier.max(1));
    }
    if fallback_multiplier.is_finite()
        && fallback_multiplier >= 1.0
        && fallback_multiplier.fract() == 0.0
    {
        EffectiveMultiplier::Integer((fallback_multiplier as u16).max(1))
    } else if fallback_multiplier.is_finite() && fallback_multiplier > 0.0 {
        EffectiveMultiplier::Fractional(fallback_multiplier)
    } else {
        EffectiveMultiplier::Integer(1)
    }
}

fn node_can_scroll(
    tree: &NodeTree,
    id: NodeId,
    tag: ScrollableTag,
    remapped: bool,
    wheel_lines: bool,
    action: ScrollAction,
    parent_integrated_v_edge: bool,
) -> bool {
    match tag {
        ScrollableTag::List => handlers::list_table::can_scroll_list(tree, id, action),
        ScrollableTag::Table => handlers::list_table::can_scroll_table(tree, id, action),
        ScrollableTag::ScrollView if remapped => {
            handlers::scroll_view::can_remapped_wheel_scroll(tree, id, action)
        }
        ScrollableTag::ScrollView => handlers::scroll_view::can_scroll(tree, id, action),
        ScrollableTag::TextArea => {
            let NodeKind::TextArea(ta) = &tree.node(id).kind else {
                unreachable!()
            };
            (ta.dispatch.can_scroll)(tree, id, action, parent_integrated_v_edge)
        }
        ScrollableTag::HexArea => {
            let NodeKind::HexArea(hex) = &tree.node(id).kind else {
                unreachable!()
            };
            (hex.dispatch.can_scroll)(tree, id, action)
        }
        #[cfg(feature = "terminal")]
        ScrollableTag::Terminal => handlers::terminal::can_scroll(tree, id, action),
        ScrollableTag::DraggableTabBar => {
            let NodeKind::DraggableTabBar(bar) = &tree.node(id).kind else {
                unreachable!()
            };
            (bar.dispatch.can_scroll)(tree, id, action)
        }
        ScrollableTag::DocumentView => handlers::document_view::can_scroll(tree, id, action),
        ScrollableTag::PanView if wheel_lines => {
            handlers::pan_view::can_scroll_by(tree, id, action, (1, 1))
        }
        ScrollableTag::PanView => handlers::pan_view::can_scroll(tree, id, action),
        ScrollableTag::NonScrollable => false,
    }
}

#[cfg(test)]
mod tests {
    use super::{DiscreteScrollLeft, handle_scroll_wheel_n};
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
                handle_scroll_wheel_n(&mut tree, wheel_down(2, 2), 1, 1.0, None),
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
        assert!(handle_scroll_wheel_n(
            &mut tree,
            wheel_down(2, 0),
            1,
            1.0,
            None
        ));

        let (_, h) = offsets(&tree, STRIP);
        assert!(h > 0, "inner strip should have panned right");
        assert_eq!(offsets(&tree, OUTER).0, 0, "outer must not scroll");
    }

    #[test]
    fn exhausted_horizontal_child_bubbles_to_vertical_ancestor() {
        let mut tree = nested_tree();

        // Drive the strip to its right edge.
        for _ in 0..200 {
            if !handle_scroll_wheel_n(&mut tree, wheel_down(2, 0), 1, 1.0, None) {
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

    fn outer_scroll_with_child(child: crate::Element) -> NodeTree {
        let column = (0..20).fold(VStack::new().child(child), |column, i| {
            column.child(
                Text::new(format!("row {i}"))
                    .height(Length::Px(1))
                    .key(format!("outer-row-{i}")),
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

    fn table_offset(tree: &NodeTree) -> usize {
        tree.iter()
            .find_map(|node| match &node.kind {
                NodeKind::Table(table) => Some(table.offset),
                _ => None,
            })
            .expect("table node")
    }

    #[test]
    fn fractional_multiplier_bubbles_past_exhausted_table_to_outer_scroll_view() {
        use crate::widgets::{Table, TableRow};

        let table: crate::Element = Table::new()
            .border(false)
            .show_scroll_indicators(false)
            .height(Length::Px(3))
            .rows((0..4).map(|i| TableRow::new([format!("t{i}")])))
            .into();
        let mut tree = outer_scroll_with_child(table);
        let mut left = DiscreteScrollLeft::default();

        // First two 0.5x ticks advance the nested Table to its bottom (offset 0 -> 1).
        assert!(!handle_scroll_wheel_n(
            &mut tree,
            wheel_down(2, 0),
            1,
            0.5,
            Some(&mut left),
        ));
        assert_eq!(table_offset(&tree), 0);
        assert_eq!(offsets(&tree, OUTER).0, 0);

        assert!(handle_scroll_wheel_n(
            &mut tree,
            wheel_down(2, 0),
            1,
            0.5,
            Some(&mut left),
        ));
        assert_eq!(table_offset(&tree), 1);
        assert_eq!(offsets(&tree, OUTER).0, 0);

        // Table is now exhausted: subsequent 0.5x ticks must accumulate on the outer ScrollView
        // instead of thrashing the fractional remainder back onto the Table.
        assert!(!handle_scroll_wheel_n(
            &mut tree,
            wheel_down(2, 0),
            1,
            0.5,
            Some(&mut left),
        ));
        assert_eq!(offsets(&tree, OUTER).0, 0);

        assert!(handle_scroll_wheel_n(
            &mut tree,
            wheel_down(2, 0),
            1,
            0.5,
            Some(&mut left),
        ));
        assert_eq!(table_offset(&tree), 1);
        assert_eq!(offsets(&tree, OUTER).0, 1);

        assert!(!handle_scroll_wheel_n(
            &mut tree,
            wheel_down(2, 0),
            1,
            0.5,
            Some(&mut left),
        ));
        assert!(handle_scroll_wheel_n(
            &mut tree,
            wheel_down(2, 0),
            1,
            0.5,
            Some(&mut left),
        ));
        assert_eq!(offsets(&tree, OUTER).0, 2);
    }

    #[test]
    fn fractional_multiplier_bubbles_past_ineligible_nested_widgets() {
        use crate::widgets::{DraggableTab, DraggableTabBar, HexArea, List, ListItem};

        let cases: [(&str, crate::Element); 4] = [
            (
                "scroll-wheel-disabled ScrollView",
                ScrollView::new()
                    .scroll_wheel(false)
                    .height(Length::Px(2))
                    .children(
                        (0..10)
                            .map(|i| Text::new(format!("inner {i}")).height(Length::Px(1)).into()),
                    )
                    .into(),
            ),
            (
                "disabled List",
                List::new()
                    .disabled(true)
                    .height(Length::Px(2))
                    .items((0..10).map(|i| ListItem::new(format!("item {i}"))))
                    .into(),
            ),
            (
                "HexArea without on_scroll",
                HexArea::new(vec![0u8; 64]).height(Length::Px(2)).into(),
            ),
            (
                "non-overflowing DraggableTabBar",
                DraggableTabBar::new()
                    .height(Length::Px(1))
                    .tabs([DraggableTab::new("A"), DraggableTab::new("B")])
                    .into(),
            ),
        ];

        for (label, child) in cases {
            let mut tree = outer_scroll_with_child(child);
            let mut left = DiscreteScrollLeft::default();

            assert!(
                !handle_scroll_wheel_n(&mut tree, wheel_down(2, 0), 1, 0.5, Some(&mut left)),
                "{label}: first 0.5x tick should store remainder on outer"
            );
            assert!(
                handle_scroll_wheel_n(&mut tree, wheel_down(2, 0), 1, 0.5, Some(&mut left)),
                "{label}: second 0.5x tick should scroll outer"
            );
            assert_eq!(
                offsets(&tree, OUTER).0,
                1,
                "{label}: outer offset after 2 ticks"
            );

            assert!(
                !handle_scroll_wheel_n(&mut tree, wheel_down(2, 0), 1, 0.5, Some(&mut left)),
                "{label}: third 0.5x tick should store remainder on outer"
            );
            assert!(
                handle_scroll_wheel_n(&mut tree, wheel_down(2, 0), 1, 0.5, Some(&mut left)),
                "{label}: fourth 0.5x tick should scroll outer again"
            );
            assert_eq!(
                offsets(&tree, OUTER).0,
                2,
                "{label}: outer offset after 4 ticks"
            );
        }
    }
}
