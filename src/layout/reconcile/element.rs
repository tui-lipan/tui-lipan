use super::overlay::reconcile_portal;
use super::state::{
    ReconcileCtx, SingleChildReconcile, reconcile_single_child_required, resolve_rect_with_auto,
};
use crate::core::element::{Element, ElementKind};
use crate::core::node::{NodeId, NodeKind, NodeTree};
use crate::layout::tag::can_reuse;
#[cfg(feature = "big-text")]
use crate::widgets::internal::reconcile_big_text;
#[cfg(feature = "image")]
use crate::widgets::internal::reconcile_image;
#[cfg(feature = "terminal")]
use crate::widgets::internal::reconcile_terminal;
use crate::widgets::internal::{
    CanvasReconcile, DividerReconcile, GridReconcile, HStackReconcile, PanViewReconcile,
    ScrollViewReconcile, SplitterReconcile, StatusBarLayoutReconcile, VStackReconcile,
    measure_input, reconcile_animated, reconcile_ascii_canvas, reconcile_button, reconcile_canvas,
    reconcile_center, reconcile_center_pin, reconcile_checkbox, reconcile_divider,
    reconcile_document_view, reconcile_drag_source, reconcile_drop_target, reconcile_effect_scope,
    reconcile_flow, reconcile_frame, reconcile_grid, reconcile_hstack, reconcile_mouse_region,
    reconcile_pan_view, reconcile_progress_bar, reconcile_scrollbar, reconcile_slider,
    reconcile_spacer, reconcile_spinner, reconcile_status_bar_layout, reconcile_tabs,
    reconcile_text, reconcile_vstack, reconcile_zstack,
};

pub(crate) struct ElementReconcile<'a> {
    pub reuse: Option<NodeId>,
    pub parent: Option<NodeId>,
    pub el: &'a Element,
    pub rect: crate::style::Rect,
}

// Never move an exiting subtree. Its old parent may still need to paint
// the frozen children while a new live instance is shown elsewhere.
fn movable_group(tree: &NodeTree, scope: crate::callback::ScopeId) -> Option<NodeId> {
    let id = *tree.movable_groups.get(&scope)?;
    if !tree.is_valid(id) || tree.node(id).epoch == tree.epoch() {
        return None;
    }
    let mut current = Some(id);
    while let Some(ancestor) = current {
        let node = tree.node(ancestor);
        if node.inert {
            return None;
        }
        // This live ancestor and its parents already participated in the
        // new layout. An exit configured on them is still dormant.
        if node.epoch == tree.epoch() {
            break;
        }
        if node.key.is_some()
            && crate::widgets::containers::exit_retention::has_exit_animation(tree, ancestor)
        {
            return None;
        }
        current = node.parent;
    }
    Some(id)
}

pub(crate) fn reconcile_element(ctx: &mut ReconcileCtx<'_>, args: ElementReconcile<'_>) -> NodeId {
    let ElementReconcile {
        reuse,
        parent,
        el,
        rect,
    } = args;
    let epoch = ctx.epoch;
    let focus = ctx.focus;
    // ThemeProvider scopes the active theme for every realized descendant.
    if let ElementKind::ThemeProvider(tp) = &el.kind {
        let prev_wrapper = ctx.overlay_state.wrapper_constraints;
        ctx.overlay_state.wrapper_constraints = Some(prev_wrapper.map_or_else(
            || crate::style::EffectiveLayoutConstraints::from(el.layout),
            |outer| {
                crate::style::EffectiveLayoutConstraints::from(el.layout).merge_effective(outer)
            },
        ));
        ctx.tree.push_active_theme(tp.theme.clone());
        let id = reconcile_element(
            ctx,
            ElementReconcile {
                reuse,
                parent,
                el: &tp.child,
                rect,
            },
        );
        ctx.tree.pop_active_theme();
        ctx.overlay_state.wrapper_constraints = prev_wrapper;
        ctx.tree.inherit_pointer_shape(id, el.pointer_shape);
        ctx.tree.inherit_host_drag(id, el.host_drag.clone());
        ctx.tree.inherit_focus_group(id, el.focus_group.clone());
        ctx.tree.inherit_semantics(id, el);
        return id;
    }
    if let ElementKind::ContextProvider(cp) = &el.kind {
        let prev_wrapper = ctx.overlay_state.wrapper_constraints;
        ctx.overlay_state.wrapper_constraints = Some(prev_wrapper.map_or_else(
            || crate::style::EffectiveLayoutConstraints::from(el.layout),
            |outer| {
                crate::style::EffectiveLayoutConstraints::from(el.layout).merge_effective(outer)
            },
        ));
        let id = reconcile_element(
            ctx,
            ElementReconcile {
                reuse,
                parent,
                el: &cp.child,
                rect,
            },
        );
        ctx.overlay_state.wrapper_constraints = prev_wrapper;
        ctx.tree.inherit_pointer_shape(id, el.pointer_shape);
        ctx.tree.inherit_host_drag(id, el.host_drag.clone());
        ctx.tree.inherit_focus_group(id, el.focus_group.clone());
        ctx.tree.inherit_semantics(id, el);
        return id;
    }
    if let ElementKind::Memo(_) = &el.kind {
        if cfg!(debug_assertions) {
            panic!("memo elements must be expanded before layout");
        }

        let id = match reuse {
            Some(id) if ctx.tree.is_valid(id) => id,
            _ => ctx.tree.alloc(),
        };
        let active_theme = ctx.tree.current_active_theme();
        let node = ctx.tree.node_mut(id);
        node.epoch = epoch;
        node.portal_suppressed = false;
        node.key = el.key.clone();
        node.automation_id = el.automation_id.clone();
        node.semantic_role = el.semantic_role;
        node.semantic_name = el.semantic_name.clone();
        node.semantic_detail = el.semantic_detail.clone();
        node.semantic_selected = el.semantic_selected;
        node.semantic_expanded = el.semantic_expanded;
        node.semantic_level = el.semantic_level;
        node.semantic_live = el.semantic_live;
        node.semantic_hidden = el.semantic_hidden;
        node.semantic_value_sensitive = el.semantic_value_sensitive;
        node.pointer_focus = el.pointer_focus;
        node.focus_cursor = el.focus_cursor;
        node.pointer_shape = el.pointer_shape;
        node.host_drag = el.host_drag.clone();
        node.parent = parent;
        node.rect = rect;
        node.set_active_theme(active_theme);
        node.children.clear();
        node.kind = NodeKind::Text(crate::widgets::internal::TextNode::from(
            crate::widgets::Text::new("ERROR: Unexpanded memo"),
        ));
        ctx.tree.set_focus_group(id, el.focus_group.clone());
        ctx.tree.note_kind_set(id);
        return id;
    }

    let id = match reuse {
        Some(id) if ctx.tree.is_valid(id) && can_reuse(ctx.tree.node(id), el) => id,
        _ => match &el.kind {
            ElementKind::Group(group) if group.movable => {
                movable_group(ctx.tree, group.scope).unwrap_or_else(|| ctx.tree.alloc())
            }
            _ => ctx.tree.alloc(),
        },
    };

    {
        let active_theme = ctx.tree.current_active_theme();
        let node = ctx.tree.node_mut(id);
        node.epoch = epoch;
        node.portal_suppressed = false;
        node.key = el.key.clone();
        node.automation_id = el.automation_id.clone();
        node.semantic_role = el.semantic_role;
        node.semantic_name = el.semantic_name.clone();
        node.semantic_detail = el.semantic_detail.clone();
        node.semantic_selected = el.semantic_selected;
        node.semantic_expanded = el.semantic_expanded;
        node.semantic_level = el.semantic_level;
        node.semantic_live = el.semantic_live;
        node.semantic_hidden = el.semantic_hidden;
        node.semantic_value_sensitive = el.semantic_value_sensitive;
        node.pointer_focus = el.pointer_focus;
        node.focus_cursor = el.focus_cursor;
        node.pointer_shape = el.pointer_shape;
        node.host_drag = el.host_drag.clone();
        node.parent = parent;
        node.set_active_theme(active_theme);
    }
    ctx.tree.set_focus_group(id, el.focus_group.clone());

    let (avail_w, avail_h) = ctx
        .overlay_state
        .constraint_avail
        .unwrap_or((rect.w, rect.h));
    let inherited_wrapper = ctx.overlay_state.wrapper_constraints;
    let resolved_layout = match inherited_wrapper {
        Some(outer) => crate::style::EffectiveLayoutConstraints::from(el.layout)
            .merge_effective(outer)
            .resolve_to_layout_constraints(avail_w, avail_h),
        None => el.layout.resolve_percentages(avail_w, avail_h),
    };
    #[cfg(feature = "devtools")]
    {
        use crate::layout::axis::{Axis, requested_cross_axis, requested_main_axis};
        // An unfocused height and animated collapse apply to a vertical
        // main axis. A horizontal stack still takes the declared height.
        let requested = match parent.map(|id| &ctx.tree.node(id).kind) {
            Some(NodeKind::HStack(_)) => (
                requested_main_axis(el, Axis::Horizontal, focus),
                requested_cross_axis(el, Axis::Horizontal),
            ),
            Some(NodeKind::VStack(_)) => (
                requested_cross_axis(el, Axis::Vertical),
                requested_main_axis(el, Axis::Vertical, focus),
            ),
            _ => (
                requested_main_axis(el, Axis::Horizontal, focus),
                requested_main_axis(el, Axis::Vertical, focus),
            ),
        };
        ctx.tree.node_mut(id).layout_sample = Some(crate::devtools::inspect::LayoutSample {
            slot: rect,
            requested,
            min: (
                resolved_layout.min_w.resolve_as_min(avail_w),
                resolved_layout.min_h.resolve_as_min(avail_h),
            ),
            max: (
                resolved_layout
                    .max_w
                    .and_then(|m| m.resolve_as_max(avail_w)),
                resolved_layout
                    .max_h
                    .and_then(|m| m.resolve_as_max(avail_h)),
            ),
        });
    }
    let preserves_constraint_avail = matches!(
        &el.kind,
        ElementKind::Group(_)
            | ElementKind::EffectScope(_)
            | ElementKind::Animated(_)
            | ElementKind::DragSource(_)
            | ElementKind::DropTarget(_)
            | ElementKind::MouseRegion(_)
    );
    let prev_constraint_avail = if preserves_constraint_avail {
        None
    } else {
        Some(ctx.overlay_state.constraint_avail.take())
    };
    let prev_wrapper_constraints = ctx.overlay_state.wrapper_constraints;
    ctx.overlay_state.wrapper_constraints = if preserves_constraint_avail {
        let mut combined = crate::style::EffectiveLayoutConstraints::from(el.layout);
        if let Some(outer) = inherited_wrapper {
            combined = combined.merge_effective(outer);
        }
        if let ElementKind::Animated(animated) = &el.kind
            && (animated.height.is_some()
                || (animated.collapse_visibility && animated.visibility.is_some()))
        {
            combined.min_h = crate::style::MinBound::ZERO;
            combined.max_h = crate::style::MaxBound::NONE;
            combined.focus_min_h = 0;
            combined.collapse_h = None;
        }
        Some(combined)
    } else {
        None
    };

    let result_id = match &el.kind {
        ElementKind::Text(text) => reconcile_text(ctx.tree, id, text, rect, &resolved_layout),
        #[cfg(feature = "big-text")]
        ElementKind::BigText(big_text) => {
            reconcile_big_text(ctx.tree, id, big_text, rect, &resolved_layout)
        }
        ElementKind::AsciiCanvas(canvas) => {
            reconcile_ascii_canvas(ctx.tree, id, canvas, rect, &resolved_layout)
        }
        ElementKind::Button(button) => {
            reconcile_button(ctx.tree, id, button, rect, &resolved_layout)
        }
        ElementKind::CustomWidget(widget) => crate::widgets::internal::reconcile_custom_widget(
            ctx.tree,
            id,
            widget,
            rect,
            &resolved_layout,
        ),
        #[cfg(feature = "image")]
        ElementKind::Image(image) => reconcile_image(ctx.tree, id, image, rect, &resolved_layout),

        ElementKind::Input(input) => {
            let (w, h) = measure_input(input);
            let rect =
                resolve_rect_with_auto(rect, &resolved_layout, input.width, input.height, w, h);

            let node = ctx.tree.node_mut(id);
            node.rect = rect;
            node.children.clear();
            let prev = match &node.kind {
                NodeKind::Input(existing) => Some(existing.as_ref()),
                _ => None,
            };
            node.kind
                .set_input(crate::widgets::internal::reconcile_input(input, prev));

            id
        }
        ElementKind::HexArea(hex_area) => {
            (hex_area.dispatch.reconcile)(ctx.tree, id, hex_area, rect, &resolved_layout)
        }
        ElementKind::TextArea(text_area) => {
            (text_area.dispatch.reconcile)(ctx.tree, id, text_area, rect, &resolved_layout)
        }
        #[cfg(feature = "terminal")]
        ElementKind::Terminal(terminal) => {
            reconcile_terminal(ctx.tree, id, terminal, rect, &resolved_layout)
        }
        ElementKind::Popover(popover) => crate::widgets::internal::reconcile_popover(
            ctx.tree,
            epoch,
            id,
            popover,
            rect,
            focus,
            ctx.overlay_state,
        ),
        ElementKind::Portal(portal) => reconcile_portal(
            ctx.tree,
            epoch,
            id,
            portal,
            &el.layout,
            focus,
            ctx.overlay_state,
        ),
        ElementKind::List(list) => (list.dispatch.reconcile)(ctx.tree, id, list, rect),
        ElementKind::Table(table) => (table.dispatch.reconcile)(ctx.tree, id, table, rect),
        ElementKind::Tabs(tabs) => reconcile_tabs(ctx.tree, id, tabs, rect, &resolved_layout),
        ElementKind::DraggableTabBar(bar) => (bar.dispatch.reconcile)(ctx.tree, id, bar, rect),
        ElementKind::Component(_component) => {
            if cfg!(debug_assertions) {
                panic!("component elements must be expanded before layout");
            }

            let node = ctx.tree.node_mut(id);
            node.rect = rect;
            node.children.clear();
            node.kind = NodeKind::Text(crate::widgets::internal::TextNode::from(
                crate::widgets::Text::new("ERROR: Unexpanded component"),
            ));

            id
        }
        ElementKind::Group(group) => {
            if group.movable {
                ctx.tree.movable_groups.insert(group.scope, id);
            }
            let old_children = {
                let node = ctx.tree.node_mut(id);
                node.rect = rect;
                node.kind = NodeKind::Group(crate::core::node::GroupNode {
                    scope: group.scope,
                    movable: group.movable,
                });
                std::mem::take(&mut node.children)
            };
            debug_assert!(
                old_children.len() <= 1,
                "group must contain at most one reusable child"
            );

            let new_children = reconcile_single_child_required(
                ctx,
                SingleChildReconcile {
                    parent_id: id,
                    child: Some(group.child.as_ref()),
                    rect,
                    old_children,
                },
            );

            let node = ctx.tree.node_mut(id);
            node.children = new_children;
            debug_assert!(
                node.children.len() == 1,
                "group must contain exactly one reconciled child"
            );

            id
        }
        ElementKind::EffectScope(scope) => {
            reconcile_effect_scope(ctx.tree, epoch, id, scope, rect, focus, ctx.overlay_state)
        }
        ElementKind::Animated(animated) => reconcile_animated(
            ctx.tree,
            epoch,
            id,
            animated,
            rect,
            focus,
            ctx.overlay_state,
        ),
        ElementKind::DragSource(source) => {
            reconcile_drag_source(ctx.tree, epoch, id, source, rect, focus, ctx.overlay_state)
        }
        ElementKind::DropTarget(target) => {
            reconcile_drop_target(ctx.tree, epoch, id, target, rect, focus, ctx.overlay_state)
        }
        ElementKind::MouseRegion(region) => {
            reconcile_mouse_region(ctx.tree, epoch, id, region, rect, focus, ctx.overlay_state)
        }
        ElementKind::ScrollView(sv) => {
            let anchor_key = sv.scroll_state_key.clone().or_else(|| el.key.clone());
            (sv.reconcile)(
                ctx,
                ScrollViewReconcile {
                    id,
                    sv,
                    scroll_key: anchor_key,
                    rect,
                },
            )
        }
        ElementKind::PanView(pan) => {
            let pan_key = pan.pan_state_key.clone().or_else(|| el.key.clone());
            reconcile_pan_view(
                ctx,
                PanViewReconcile {
                    id,
                    pan,
                    pan_key,
                    rect,
                    constraints: &resolved_layout,
                },
            )
        }
        ElementKind::Divider(div) => reconcile_divider(
            ctx,
            DividerReconcile {
                id,
                divider: div,
                rect,
                constraints: &resolved_layout,
            },
        ),
        ElementKind::Scrollbar(scrollbar) => {
            reconcile_scrollbar(ctx.tree, id, scrollbar, rect, &resolved_layout)
        }
        ElementKind::Spacer(spacer) => {
            reconcile_spacer(ctx.tree, id, spacer, rect, &resolved_layout)
        }
        ElementKind::KeyCapture(capture) => crate::widgets::internal::reconcile_key_capture(
            ctx.tree,
            id,
            capture,
            rect,
            &resolved_layout,
        ),
        ElementKind::VStack(vs) => {
            let old_children = {
                let node = ctx.tree.node_mut(id);
                node.rect = rect;
                if let NodeKind::VStack(existing) = &mut node.kind {
                    // Update element-derived fields in place;
                    // layout_cache and last_focused_key are preserved automatically.
                    existing.props = vs.props.clone();
                    existing.tab_titles = vs.tab_titles.clone();
                    existing.active_tab = vs.active_tab;
                    existing.on_tab_change = vs.on_tab_change.clone();
                    existing.active_tab_style = vs.active_tab_style;
                    existing.inactive_tab_style = vs.inactive_tab_style;
                    existing.tab_variant = vs.tab_variant;
                    existing.title_prefix = vs.title_prefix.clone();
                } else {
                    node.kind = NodeKind::VStack(crate::widgets::internal::StackNode {
                        props: vs.props.clone(),
                        tab_titles: vs.tab_titles.clone(),
                        active_tab: vs.active_tab,
                        on_tab_change: vs.on_tab_change.clone(),
                        active_tab_style: vs.active_tab_style,
                        inactive_tab_style: vs.inactive_tab_style,
                        tab_variant: vs.tab_variant,
                        title_prefix: vs.title_prefix.clone(),
                        layout_cache: None,
                        exiting: Vec::new(),
                        last_focused_key: None,
                    });
                }
                std::mem::take(&mut node.children)
            };

            let inner = rect.inner(vs.props.border, vs.props.padding);
            let prev_local_host_bounds = ctx.overlay_state.push_local_host_clip(inner);
            let new_children = reconcile_vstack(
                ctx,
                VStackReconcile {
                    parent: id,
                    old_children,
                    vs,
                    bounds: inner,
                },
            );
            ctx.overlay_state.local_host_bounds = prev_local_host_bounds;

            let node = ctx.tree.node_mut(id);
            node.children = new_children;

            id
        }
        ElementKind::HStack(hs) => {
            let old_children = {
                let node = ctx.tree.node_mut(id);
                node.rect = rect;
                if let NodeKind::HStack(existing) = &mut node.kind {
                    // Update only the element-derived field in place;
                    // layout_cache, last_focused_key, and tab fields are preserved.
                    existing.props = hs.props.clone();
                } else {
                    node.kind = NodeKind::HStack(crate::widgets::internal::StackNode {
                        props: hs.props.clone(),
                        tab_titles: Vec::new(),
                        active_tab: 0,
                        on_tab_change: None,
                        active_tab_style: crate::style::StyleSlot::Inherit,
                        inactive_tab_style: crate::style::Style::default(),
                        tab_variant: crate::widgets::TabVariant::default(),
                        title_prefix: None,
                        layout_cache: None,
                        exiting: Vec::new(),
                        last_focused_key: None,
                    });
                }
                std::mem::take(&mut node.children)
            };

            let inner = rect.inner(hs.props.border, hs.props.padding);
            let prev_local_host_bounds = ctx.overlay_state.push_local_host_clip(inner);
            let new_children = reconcile_hstack(
                ctx,
                HStackReconcile {
                    parent: id,
                    old_children,
                    hs,
                    bounds: inner,
                },
            );
            ctx.overlay_state.local_host_bounds = prev_local_host_bounds;

            let node = ctx.tree.node_mut(id);
            node.children = new_children;

            id
        }
        ElementKind::Grid(grid) => {
            let old_children = {
                let node = ctx.tree.node_mut(id);
                node.rect = rect;
                if let NodeKind::Grid(existing) = &mut node.kind {
                    existing.props = grid.props.clone();
                } else {
                    node.kind = NodeKind::Grid(crate::widgets::internal::GridNode {
                        props: grid.props.clone(),
                        layout_cache: None,
                    });
                }
                std::mem::take(&mut node.children)
            };

            let prev_local_host_bounds = ctx
                .overlay_state
                .push_local_host_clip(rect.inner(grid.props.border, grid.props.padding));
            let new_children = reconcile_grid(
                ctx,
                GridReconcile {
                    parent: id,
                    old_children,
                    grid,
                    bounds: rect,
                },
            );
            ctx.overlay_state.local_host_bounds = prev_local_host_bounds;

            let node = ctx.tree.node_mut(id);
            node.children = new_children;

            id
        }
        ElementKind::Flow(flow) => reconcile_flow(ctx, id, flow, rect),
        ElementKind::Canvas(canvas) => reconcile_canvas(
            ctx,
            CanvasReconcile {
                id,
                canvas,
                rect,
                constraints: &resolved_layout,
            },
        ),
        ElementKind::Splitter(splitter) => {
            let old_children = {
                let node = ctx.tree.node_mut(id);
                node.rect = rect;
                std::mem::take(&mut node.children)
            };

            let new_children = crate::widgets::internal::reconcile_splitter(
                ctx,
                SplitterReconcile {
                    parent: id,
                    old_children,
                    splitter,
                    bounds: rect,
                    constraints: &resolved_layout,
                },
            );

            let node = ctx.tree.node_mut(id);
            node.children = new_children;

            id
        }
        ElementKind::ZStack(zs) => {
            reconcile_zstack(ctx.tree, id, zs, rect, focus, ctx.overlay_state, epoch)
        }
        ElementKind::Center(center) => {
            reconcile_center(ctx.tree, id, center, rect, focus, ctx.overlay_state, epoch)
        }
        ElementKind::CenterPin(cp) => {
            reconcile_center_pin(ctx.tree, id, cp, rect, focus, ctx.overlay_state, epoch)
        }
        ElementKind::Frame(frame) => {
            reconcile_frame(ctx.tree, epoch, id, frame, rect, focus, ctx.overlay_state)
        }
        ElementKind::StatusBarLayout(layout) => reconcile_status_bar_layout(
            ctx,
            StatusBarLayoutReconcile {
                id,
                layout,
                rect,
                constraints: &resolved_layout,
            },
        ),
        ElementKind::Checkbox(checkbox) => {
            reconcile_checkbox(ctx.tree, id, checkbox, rect, &resolved_layout)
        }
        ElementKind::ProgressBar(progress) => {
            reconcile_progress_bar(ctx.tree, id, progress, rect, &resolved_layout)
        }
        ElementKind::Spinner(spinner) => reconcile_spinner(ctx.tree, id, spinner, rect),
        ElementKind::Slider(slider) => {
            reconcile_slider(ctx.tree, id, slider, rect, &resolved_layout)
        }
        ElementKind::Sparkline(sparkline) => {
            sparkline.reconcile(ctx.tree, id, rect, &resolved_layout)
        }
        ElementKind::Chart(chart) => chart.reconcile(ctx.tree, id, rect, &resolved_layout),
        ElementKind::Graph(diagram) => diagram.reconcile(ctx.tree, id, rect, &resolved_layout),
        ElementKind::SequenceDiagram(diagram) => {
            diagram.reconcile(ctx.tree, id, rect, &resolved_layout)
        }
        ElementKind::Flowchart(diagram) => diagram.reconcile(ctx.tree, id, rect, &resolved_layout),
        ElementKind::ClassDiagram(diagram) => {
            diagram.reconcile(ctx.tree, id, rect, &resolved_layout)
        }
        ElementKind::StateDiagram(diagram) => {
            diagram.reconcile(ctx.tree, id, rect, &resolved_layout)
        }
        ElementKind::ErDiagram(diagram) => diagram.reconcile(ctx.tree, id, rect, &resolved_layout),
        ElementKind::GanttDiagram(diagram) => {
            diagram.reconcile(ctx.tree, id, rect, &resolved_layout)
        }
        ElementKind::Heatmap(heatmap) => heatmap.reconcile(ctx.tree, id, rect, &resolved_layout),
        ElementKind::DocumentView(dv) => {
            reconcile_document_view(ctx.tree, id, parent, dv, rect, &resolved_layout)
        }
        ElementKind::ThemeProvider(_) => {
            // Handled by early return above; unreachable.
            unreachable!("ThemeProvider should be handled before node allocation")
        }
        ElementKind::ContextProvider(_) => {
            unreachable!("ContextProvider should be handled before node allocation")
        }
        ElementKind::Memo(_) => unreachable!("Memo should be handled before node allocation"),
    };

    if let Some(prev) = prev_constraint_avail {
        ctx.overlay_state.constraint_avail = prev;
    }
    ctx.overlay_state.wrapper_constraints = prev_wrapper_constraints;

    // Incrementally track hover/mouse/animation capabilities instead of a
    // post-reconciliation full-tree DFS (refresh_hoverables).
    ctx.tree.note_kind_set(result_id);

    result_id
}
