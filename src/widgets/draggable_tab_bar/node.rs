use std::cell::RefCell;
use std::sync::Arc;
use std::time::Duration;

use crate::callback::{Callback, KeyHandler};
use crate::core::event::MouseEvent;
use crate::core::node::{Node, NodeId, NodeTree, SecondaryPress, WidgetNode};
use crate::render::tree::RenderState;
use crate::style::{
    BorderStyle, FileIconPalette, Padding, Rect, Style, StyleSlot, Theme, ThemeRole,
};
use crate::widgets::label::{FullPaint, LabelClock, LabelSpec, LabelWindow};
use crate::widgets::{LabelPresentation, TabsEvent};
use std::collections::HashMap;

use super::{
    DragReorderMode, DraggableTab, DraggableTabActionEvent, DraggableTabBar,
    DraggableTabBarOverflow, DraggableTabBarVariant, DraggableTabCloseEvent,
    DraggableTabDragEndEvent, DraggableTabDragOutsideEvent, DraggableTabDragStartEvent,
    DraggableTabReorderEvent, DraggableTabTransferEvent, OverflowLabels, PositionLabelFormatter,
    TabDisplayOptions, TabViewportOptions, TabWidthLock,
};
use crate::utils::file_icons::FileIconOverride;
use crate::widgets::file_tree::FileIconStyle;

#[derive(Clone, PartialEq, Eq)]
struct TabLabelKey {
    label: Arc<str>,
    width: usize,
}

#[derive(Clone, Default)]
pub(crate) struct TabLabelClocks(RefCell<HashMap<usize, LabelClock<TabLabelKey>>>);

impl TabLabelClocks {
    pub(crate) fn interval(&self) -> Option<Duration> {
        self.0
            .borrow()
            .values()
            .filter_map(LabelClock::interval)
            .min()
    }

    pub(crate) fn full_paint(&self, phase: FullPaint) {
        self.0.borrow_mut().retain(|_, clock| {
            clock.full_paint(phase);
            clock.has_state()
        });
    }

    pub(crate) fn window(
        &self,
        spec: &LabelSpec<'_>,
        presentation: &LabelPresentation,
        index: usize,
        label: &Arc<str>,
        active: bool,
    ) -> LabelWindow {
        let target = TabLabelKey {
            label: label.clone(),
            width: spec.width,
        };
        let mut clocks = self.0.borrow_mut();
        let clock = clocks.entry(index).or_default();
        let position = presentation.position(spec, clock, &target, active);
        let mut window = spec.window(presentation, &position);
        // A disabled bar still shows static overflow effects.
        clock.record(target, presentation, &position, &mut window);
        if !clock.has_state() {
            clocks.remove(&index);
        }
        window
    }
}

type ProjectSemanticChildrenFn = fn(
    &Node,
    &DraggableTabBarNode,
    Rect,
    Rect,
    bool,
    Option<u64>,
    &mut std::collections::HashSet<u64>,
) -> Vec<crate::automation::SemanticNode>;

/// Layout, paint, input, drag and semantic entry points for `DraggableTabBar`.
///
/// Shared dispatchers call through this table so the linker can drop the tab
/// bar implementation from apps that never construct a `DraggableTabBar`.
pub(crate) struct DraggableTabBarDispatch {
    pub(crate) measure: fn(&DraggableTabBar) -> (u16, u16),
    pub(crate) reconcile: fn(&mut NodeTree, NodeId, &DraggableTabBar, Rect) -> NodeId,
    pub(crate) paint: fn(
        &mut RenderState<'_, '_, '_>,
        NodeId,
        &DraggableTabBarNode,
        Rect,
        crate::render::layout::Rect,
        Option<Rect>,
    ),
    pub(crate) hit_test_refinement: fn(&DraggableTabBarNode, i16, i16, Rect) -> Option<bool>,
    pub(crate) dispatch_context_menu: fn(&DraggableTabBarNode, SecondaryPress) -> bool,
    pub(crate) interactive_pointer_shape_at:
        fn(&DraggableTabBarNode, i16, i16, Rect) -> Option<crate::PointerShape>,
    pub(crate) handle_key: fn(&NodeTree, NodeId, crate::core::event::KeyEvent) -> bool,
    pub(crate) can_scroll: fn(&NodeTree, NodeId, crate::widgets::internal::ScrollAction) -> bool,
    pub(crate) handle_scroll:
        fn(&mut NodeTree, NodeId, crate::widgets::internal::ScrollAction) -> bool,
    pub(crate) gather_action: fn(
        &Node,
        &DraggableTabBarNode,
        i16,
        i16,
    ) -> Option<crate::app::input::mouse::DraggableTabBarAction>,
    pub(crate) middle_click: fn(&mut NodeTree, NodeId, u16, u16) -> bool,
    pub(crate) scroll_step_overflow: fn(&mut NodeTree, NodeId, bool) -> bool,
    pub(crate) lock_closed_tab_width: fn(&mut NodeTree, NodeId, usize),
    pub(crate) ensure_tab_visible: fn(&mut NodeTree, NodeId, usize) -> bool,
    pub(crate) hover_target: fn(
        &Node,
        &DraggableTabBarNode,
        u16,
        u16,
    ) -> Option<crate::app::interaction_state::HoverPaintTarget>,
    pub(crate) scroll_drag_edge:
        fn(&mut NodeTree, u16, u16, &crate::app::input::drag::DraggableTabBarDrag) -> bool,
    pub(crate) handle_drag: fn(
        &mut NodeTree,
        u16,
        u16,
        crate::app::input::drag::DraggableTabBarDrag,
    ) -> Option<crate::app::input::drag::DraggableTabBarDragStep>,
    pub(crate) sync_pending_swap:
        fn(&mut NodeTree, &crate::app::input::drag::DraggableTabBarDrag) -> bool,
    pub(crate) release_drag:
        fn(&mut NodeTree, crate::app::input::drag::DraggableTabBarDrag, u16, u16) -> bool,
    pub(crate) cancel_drag: fn(&mut NodeTree, crate::app::input::drag::DraggableTabBarDrag) -> bool,
    pub(crate) report_outside: fn(&NodeTree, &crate::app::input::drag::DraggableTabBarDrag),
    pub(crate) advance_spinners: fn(&mut DraggableTabBarNode, usize, &mut usize) -> bool,
    pub(crate) project_semantic_children: ProjectSemanticChildrenFn,
}

pub(super) static DRAGGABLE_TAB_BAR_DISPATCH: DraggableTabBarDispatch = DraggableTabBarDispatch {
    measure: super::layout::measure_draggable_tab_bar,
    reconcile: super::reconcile::reconcile_draggable_tab_bar,
    paint: crate::render::renderers::draggable_tab_bar::render_draggable_tab_bar_node,
    hit_test_refinement: draggable_tab_bar_hit_test_refinement,
    dispatch_context_menu: draggable_tab_bar_dispatch_context_menu,
    interactive_pointer_shape_at: draggable_tab_bar_interactive_pointer_shape_at,
    handle_key: crate::app::input::handlers::tabs::handle_draggable_tab_bar_key,
    can_scroll: crate::app::input::handlers::tabs::can_scroll_tab_bar,
    handle_scroll: crate::app::input::handlers::tabs::handle_tab_bar_scroll,
    gather_action: crate::app::input::mouse::gather_draggable_tab_bar_action,
    middle_click: middle_click_node,
    scroll_step_overflow: scroll_step_overflow_node,
    lock_closed_tab_width: lock_closed_tab_width_node,
    ensure_tab_visible: ensure_tab_visible_node,
    hover_target: hover_target_for_node,
    scroll_drag_edge: crate::app::input::drag::scroll_draggable_tab_bar_drag_edge,
    handle_drag: crate::app::input::drag::handle_draggable_tab_bar_drag,
    sync_pending_swap: crate::app::input::drag::sync_draggable_tab_bar_pending_swap,
    release_drag: crate::app::input::drag::release_draggable_tab_bar_drag,
    cancel_drag: crate::app::input::drag::cancel_draggable_tab_bar_drag,
    report_outside: crate::app::input::drag::report_draggable_tab_outside,
    advance_spinners: crate::app::runner::advance_tab_spinners,
    project_semantic_children: crate::automation::project_draggable_tab_bar_children,
};

#[cfg(test)]
pub(crate) fn draggable_tab_bar_dispatch() -> &'static DraggableTabBarDispatch {
    &DRAGGABLE_TAB_BAR_DISPATCH
}

#[derive(Clone)]
pub struct DraggableTabBarNode {
    pub(crate) dispatch: &'static DraggableTabBarDispatch,
    pub tabs: Arc<[DraggableTab]>,
    pub selected: Option<usize>,
    pub style: Style,
    pub focus_style: StyleSlot,
    pub hover_style: StyleSlot,
    pub tab_hover_style: StyleSlot,
    pub active_style: StyleSlot,
    pub close_style: Style,
    pub close_hover_style: Style,
    pub divider: char,
    pub caps: Option<(char, char)>,
    pub border: bool,
    pub border_style: BorderStyle,
    pub padding: Padding,
    pub variant: DraggableTabBarVariant,
    pub accent_symbol: char,
    pub active_accent_symbol: char,
    pub accent_style: Style,
    pub active_accent_style: Style,
    pub close_symbol: Arc<str>,
    pub show_close_buttons: bool,
    pub close_on_hover_only: bool,
    pub(crate) label_presentation: LabelPresentation,
    pub(crate) label_clocks: TabLabelClocks,
    pub tab_max_width: Option<u16>,
    pub overflow: DraggableTabBarOverflow,
    pub scroll_wheel: bool,
    pub show_overflow_controls: bool,
    pub overflow_style: Style,
    pub overflow_hover_style: Style,
    pub overflow_labels: OverflowLabels,
    pub position_label: Option<PositionLabelFormatter>,
    pub empty_text: Option<Arc<str>>,
    pub empty_text_style: Style,
    pub scroll_offset: usize,
    pub scroll_override: Option<usize>,
    pub previous_selected: Option<usize>,
    pub width_lock: Option<TabWidthLock>,
    pub pending_swap: Option<(usize, usize)>,
    pub show_file_icons: bool,
    pub file_icon_style: FileIconStyle,
    pub file_icon_palette: FileIconPalette,
    pub file_icon_overrides: HashMap<Arc<str>, FileIconOverride>,
    pub bar_id: Option<Arc<str>>,
    pub drag_group: Option<Arc<str>>,
    pub drop_area: Option<crate::core::element::Key>,
    pub draggable: bool,
    pub drag_preview: bool,
    pub reorder_mode: DragReorderMode,
    pub drag_threshold: u16,
    pub on_select: Option<Callback<TabsEvent>>,
    transfer_select: Option<Callback<TabsEvent>>,
    transfer_select_id: Option<Callback<crate::TabIdEvent>>,
    pub on_action: Option<Callback<DraggableTabActionEvent>>,
    pub on_close: Option<Callback<DraggableTabCloseEvent>>,
    pub on_reorder: Option<Callback<DraggableTabReorderEvent>>,
    pub on_transfer: Option<Callback<DraggableTabTransferEvent>>,
    pub on_drag_start: Option<Callback<DraggableTabDragStartEvent>>,
    pub on_drag_end: Option<Callback<DraggableTabDragEndEvent>>,
    pub on_drag_outside: Option<Callback<DraggableTabDragOutsideEvent>>,
    pub on_click: Option<Callback<MouseEvent>>,
    pub on_context_menu: Option<Callback<(Option<usize>, MouseEvent)>>,
    pub on_key: Option<KeyHandler>,
    pub disabled: bool,
    pub disabled_style: Style,
    pub focusable: bool,
    pub tab_stop: bool,
    pub on_focus: Option<Callback<()>>,
    pub on_blur: Option<Callback<()>>,
}

impl DraggableTabBarNode {
    // At transfer time the destination still contains the *previous* occupant of this slot.
    pub(crate) fn incoming_selection(
        &self,
        id: Option<crate::ItemId>,
    ) -> Option<Callback<TabsEvent>> {
        let legacy = self.transfer_select.clone();
        let (Some(id), Some(cb)) = (id, self.transfer_select_id.clone()) else {
            return legacy;
        };
        if self.tabs.iter().any(|tab| tab.id.as_ref() == Some(&id)) {
            return legacy;
        }
        Some(Callback::new(move |event: TabsEvent| {
            cb.emit(crate::TabIdEvent {
                id: id.clone(),
                index: event.index,
            });
            if let Some(cb) = &legacy {
                cb.emit(event);
            }
        }))
    }

    /// Returns the displayed tab order, labels (with `position_label` applied, including across any
    /// active `pending_swap` drag preview), and effective selected index.
    pub(crate) fn displayed_tabs(&self) -> (Vec<DraggableTab>, Option<usize>) {
        let mut tabs = self.tabs.to_vec();
        let mut selected = self.selected;
        let swapped = if let Some((from, to)) = self.pending_swap
            && from < tabs.len()
            && to < tabs.len()
            && from != to
        {
            let order = super::DraggableTabReorderEvent::new(from, to)
                .order(tabs.len(), |index| tabs[index].vacant);
            tabs = order.iter().map(|&index| tabs[index].clone()).collect();
            selected = selected.map(|active| {
                order
                    .iter()
                    .position(|&index| index == active)
                    .unwrap_or(active)
            });
            Some((from.min(to), from.max(to)))
        } else {
            None
        };
        if let Some(format) = &self.position_label {
            for (position, tab) in tabs.iter_mut().enumerate() {
                if let Some(base) = &tab.base_label {
                    if swapped.is_some_and(|(first, last)| position >= first && position <= last) {
                        tab.label = format(position, base);
                    }
                } else {
                    let base = tab.label.clone();
                    tab.label = format(position, &base);
                    tab.base_label = Some(base);
                }
            }
        }
        (tabs, selected)
    }

    /// Smallest requested animation interval among animated per-tab effects, if any.
    pub(crate) fn animated_effect_interval(&self) -> Option<std::time::Duration> {
        crate::style::effects_animation_interval(
            self.tabs.iter().flat_map(|tab| tab.effects.iter()),
        )
    }

    fn pointer_target_is_actionable(&self, target: super::DraggableTabHitTarget) -> bool {
        use super::{DraggableTabHitPart, DraggableTabHitTarget, DraggableTabKind};
        match target {
            DraggableTabHitTarget::Overflow(_) => self.show_overflow_controls,
            DraggableTabHitTarget::Tab(hit) if self.tabs[hit.index].disabled => false,
            DraggableTabHitTarget::Tab(hit) => match hit.part {
                DraggableTabHitPart::Close => self.on_close.is_some(),
                DraggableTabHitPart::Body => match self.tabs[hit.index].kind {
                    DraggableTabKind::Action => self.on_action.is_some(),
                    DraggableTabKind::Tab => {
                        self.on_select.is_some()
                            || (self.can_drag_tabs()
                                && super::is_reorderable_tab(&self.tabs[hit.index]))
                    }
                },
            },
        }
    }

    fn can_drag_tabs(&self) -> bool {
        self.draggable
            && (self.on_reorder.is_some()
                || self.on_transfer.is_some()
                || self.on_drag_start.is_some())
    }

    pub(crate) fn display_options(&self) -> TabDisplayOptions<'_> {
        TabDisplayOptions {
            variant: self.variant,
            divider: self.divider,
            accent_symbol: self.accent_symbol,
            close_symbol: &self.close_symbol,
            show_close_buttons: self.show_close_buttons,
            tab_max_width: self.tab_max_width,
            overflow: self.overflow,
            show_file_icons: self.show_file_icons,
            file_icon_style: self.file_icon_style,
            file_icon_palette: &self.file_icon_palette,
            file_icon_overrides: &self.file_icon_overrides,
            width_lock: self.width_lock,
        }
    }

    pub(crate) fn viewport_options(&self, viewport_width: usize) -> TabViewportOptions {
        TabViewportOptions {
            scroll_offset: self.scroll_offset,
            viewport_width,
            show_overflow_controls: self.show_overflow_controls,
            overflow_labels: self.overflow_labels.clone(),
        }
    }

    pub(crate) fn lock_closed_tab_width(&mut self, index: usize, viewport_width: usize) {
        let Some(replacement) = self.tabs.get(index + 1) else {
            self.width_lock = None;
            return;
        };
        // Action tabs (e.g. trailing `+`) must not inherit a closed tab's width.
        // A fixed selectable tab is still a normal tab for this lock.
        if !super::is_selectable_tab(replacement) {
            self.width_lock = None;
            return;
        }
        let layout = DraggableTabBar::viewport_layout(
            &self.tabs,
            &self.display_options(),
            &self.viewport_options(viewport_width),
        );
        self.width_lock = layout
            .visible_tabs
            .iter()
            .find(|tab| tab.index == index)
            .map(|tab| TabWidthLock {
                index,
                width: tab.metrics.width,
            });
    }
}

fn draggable_tab_bar_hit_test_refinement(
    bar: &DraggableTabBarNode,
    x: i16,
    y: i16,
    rect: crate::Rect,
) -> Option<bool> {
    let inner = rect.inner(bar.border, bar.padding);
    if y != inner.y || !inner.contains(x, y) || !bar.tabs.iter().any(|tab| tab.disabled) {
        return None;
    }
    let super::DraggableTabHitTarget::Tab(hit) = DraggableTabBar::hit_target_at_view_col(
        &bar.tabs,
        &bar.display_options(),
        &bar.viewport_options(inner.w as usize),
        (x - inner.x) as usize,
    )?
    else {
        return None;
    };
    bar.tabs[hit.index].disabled.then_some(false)
}

fn draggable_tab_bar_dispatch_context_menu(
    bar: &DraggableTabBarNode,
    press: SecondaryPress,
) -> bool {
    let SecondaryPress {
        mouse,
        rect,
        parent_border_x: _parent_border_x,
    } = press;
    crate::widgets::context_menu::emit_context_menu(bar.on_context_menu.as_ref(), mouse, || {
        let inner = rect.inner(bar.border, bar.padding);
        let index = if inner.contains(mouse.x as i16, mouse.y as i16) && mouse.y as i16 == inner.y {
            let col = (mouse.x as i16).saturating_sub(inner.x) as usize;
            match crate::widgets::DraggableTabBar::hit_target_at_view_col(
                &bar.tabs,
                &bar.display_options(),
                &bar.viewport_options(inner.w as usize),
                col,
            ) {
                Some(crate::widgets::draggable_tab_bar::DraggableTabHitTarget::Tab(tab)) => {
                    Some(tab.index)
                }
                _ => None,
            }
        } else {
            None
        };
        Some(index)
    })
}

fn draggable_tab_bar_interactive_pointer_shape_at(
    bar: &DraggableTabBarNode,
    x: i16,
    y: i16,
    rect: crate::Rect,
) -> Option<crate::PointerShape> {
    if bar.disabled {
        return None;
    }
    let inner = rect.inner(bar.border, bar.padding);
    if y != inner.y || !inner.contains(x, y) {
        return None;
    }
    let target = DraggableTabBar::hit_target_at_view_col(
        &bar.tabs,
        &bar.display_options(),
        &bar.viewport_options(inner.w as usize),
        (x - inner.x) as usize,
    )?;
    bar.pointer_target_is_actionable(target)
        .then_some(crate::PointerShape::Pointer)
}

fn middle_click_node(tree: &mut NodeTree, hit: NodeId, x: u16, y: u16) -> bool {
    let node = tree.node(hit);
    let crate::core::node::NodeKind::DraggableTabBar(node_tabs) = &node.kind else {
        return false;
    };
    if node_tabs.disabled || node_tabs.tabs.is_empty() {
        return false;
    }
    let Some(on_close) = node_tabs.on_close.clone() else {
        return false;
    };
    let inner = node.rect.inner(node_tabs.border, node_tabs.padding);
    if !inner.contains(x as i16, y as i16) {
        return false;
    }
    let col = (x as i32).saturating_sub(inner.x as i32) as usize;
    let Some(super::DraggableTabHitTarget::Tab(tab_hit)) = DraggableTabBar::hit_target_at_view_col(
        &node_tabs.tabs,
        &node_tabs.display_options(),
        &node_tabs.viewport_options(inner.w as usize),
        col,
    ) else {
        return false;
    };
    if !node_tabs
        .tabs
        .get(tab_hit.index)
        .is_some_and(super::is_closeable_tab)
    {
        return false;
    }

    let inner_w = inner.w as usize;
    if let crate::core::node::NodeKind::DraggableTabBar(node_tabs) = &mut tree.node_mut(hit).kind {
        node_tabs.lock_closed_tab_width(tab_hit.index, inner_w);
    }
    on_close.emit(DraggableTabCloseEvent {
        index: tab_hit.index,
    });
    true
}

fn scroll_step_overflow_node(tree: &mut NodeTree, id: NodeId, step_right: bool) -> bool {
    if !tree.is_valid(id) {
        return false;
    }
    let rect = tree.node(id).rect;
    let crate::core::node::NodeKind::DraggableTabBar(node_tabs) = &mut tree.node_mut(id).kind
    else {
        return false;
    };
    let inner = rect.inner(node_tabs.border, node_tabs.padding);
    let next = DraggableTabBar::scroll_offset_for_step(
        &node_tabs.tabs,
        &node_tabs.display_options(),
        &node_tabs.viewport_options(inner.w as usize),
        step_right,
        super::TAB_SCROLL_BUTTON_STEP_CHARS,
    );
    if next != node_tabs.scroll_offset {
        node_tabs.scroll_offset = next;
        node_tabs.scroll_override = Some(next);
        return true;
    }
    false
}

fn lock_closed_tab_width_node(tree: &mut NodeTree, id: NodeId, tab_index: usize) {
    if !tree.is_valid(id) {
        return;
    }
    let rect = tree.node(id).rect;
    if let crate::core::node::NodeKind::DraggableTabBar(node_tabs) = &mut tree.node_mut(id).kind {
        let inner = rect.inner(node_tabs.border, node_tabs.padding);
        node_tabs.lock_closed_tab_width(tab_index, inner.w as usize);
    }
}

fn ensure_tab_visible_node(tree: &mut NodeTree, id: NodeId, tab_index: usize) -> bool {
    if !tree.is_valid(id) {
        return false;
    }
    let rect = tree.node(id).rect;
    let crate::core::node::NodeKind::DraggableTabBar(node_tabs) = &mut tree.node_mut(id).kind
    else {
        return false;
    };
    let inner = rect.inner(node_tabs.border, node_tabs.padding);
    if inner.w == 0 {
        return false;
    }
    let next = DraggableTabBar::scroll_offset_to_reveal_tab(
        &node_tabs.tabs,
        &node_tabs.display_options(),
        &node_tabs.viewport_options(inner.w as usize),
        tab_index,
    );
    if next != node_tabs.scroll_offset {
        node_tabs.scroll_offset = next;
        node_tabs.scroll_override = Some(next);
        return true;
    }
    false
}

fn hover_target_for_node(
    node: &Node,
    tabs: &DraggableTabBarNode,
    x: u16,
    y: u16,
) -> Option<crate::app::interaction_state::HoverPaintTarget> {
    if tabs.disabled || tabs.tabs.is_empty() {
        return None;
    }
    let inner = node.rect.inner(tabs.border, tabs.padding);
    if y as i16 != inner.y || !inner.contains(x as i16, y as i16) {
        return None;
    }
    let display = tabs.display_options();
    let viewport = tabs.viewport_options(inner.w as usize);
    let layout = DraggableTabBar::viewport_layout(&tabs.tabs, &display, &viewport);
    let normalized_viewport = TabViewportOptions {
        scroll_offset: layout.offset,
        viewport_width: inner.w as usize,
        show_overflow_controls: tabs.show_overflow_controls,
        overflow_labels: tabs.overflow_labels.clone(),
    };
    let col = (x as i32).saturating_sub(inner.x as i32).max(0) as usize;
    DraggableTabBar::hit_target_at_view_col(&tabs.tabs, &display, &normalized_viewport, col)
        .map(crate::app::interaction_state::HoverPaintTarget::DraggableTabBar)
}

impl WidgetNode for DraggableTabBarNode {
    fn hit_test_refinement(&self, x: i16, y: i16, rect: crate::Rect) -> Option<bool> {
        (self.dispatch.hit_test_refinement)(self, x, y, rect)
    }

    fn has_secondary_click(
        &self,
        button: crate::core::event::MouseButton,
        _mods: crate::core::event::KeyMods,
    ) -> bool {
        button == crate::core::event::MouseButton::Right
            && !self.disabled
            && self.on_context_menu.is_some()
    }

    fn dispatch_context_menu(&self, press: SecondaryPress) -> bool {
        (self.dispatch.dispatch_context_menu)(self, press)
    }

    fn interactive_pointer_shape_at(
        &self,
        x: i16,
        y: i16,
        rect: crate::Rect,
    ) -> Option<crate::PointerShape> {
        (self.dispatch.interactive_pointer_shape_at)(self, x, y, rect)
    }

    fn is_disabled(&self) -> bool {
        self.disabled
    }
    fn is_focusable(&self) -> bool {
        self.focusable
    }

    fn is_tab_stop(&self) -> bool {
        self.focusable && self.tab_stop
    }

    fn on_focus_callback(&self) -> Option<&Callback<()>> {
        self.on_focus.as_ref()
    }

    fn on_blur_callback(&self) -> Option<&Callback<()>> {
        self.on_blur.as_ref()
    }

    fn has_on_click(&self) -> bool {
        !self.disabled
            && (self.on_click.is_some()
                || self.on_select.is_some()
                || self.on_action.is_some()
                || self.on_close.is_some()
                || self.on_reorder.is_some()
                || self.on_transfer.is_some()
                || self.on_drag_start.is_some()
                || self.show_overflow_controls
                || self.scroll_wheel)
    }

    fn is_hoverable_for_theme(&self, theme: &Theme) -> bool {
        if self.disabled {
            return false;
        }
        self.on_click.is_some()
            || self.label_presentation.marquee.on_hover()
            || self.on_action.is_some()
            || self.on_close.is_some()
            || self.show_overflow_controls
            || self.hover_style.resolves_non_empty(theme, ThemeRole::Hover)
            || self
                .tab_hover_style
                .resolves_non_empty(theme, ThemeRole::ItemHover)
            || !self.close_hover_style.is_empty()
            // A hover-only close paints differently under the cursor - the symbol appears and the
            // label gives back the cells it was borrowing - so the bar has to be hover-tracked
            // even when nothing else about it reacts to the pointer.
            || (self.close_on_hover_only
                && self.show_close_buttons
                && self.tabs.iter().any(|tab| tab.closeable))
    }
}

impl From<DraggableTabBar> for DraggableTabBarNode {
    fn from(value: DraggableTabBar) -> Self {
        Self {
            dispatch: value.dispatch,
            tabs: value.tabs,
            selected: value.selected,
            style: value.style,
            focus_style: value.focus_style,
            hover_style: value.hover_style,
            tab_hover_style: value.tab_hover_style,
            active_style: value.active_style,
            close_style: value.close_style,
            close_hover_style: value.close_hover_style,
            divider: value.divider,
            caps: value.caps,
            border: value.border,
            border_style: value.border_style,
            padding: value.padding,
            variant: value.variant,
            accent_symbol: value.accent_symbol,
            active_accent_symbol: value.active_accent_symbol,
            accent_style: value.accent_style,
            active_accent_style: value.active_accent_style,
            close_symbol: value.close_symbol,
            show_close_buttons: value.show_close_buttons,
            close_on_hover_only: value.close_on_hover_only,
            label_presentation: value.label_presentation,
            label_clocks: TabLabelClocks::default(),
            tab_max_width: value.tab_max_width,
            overflow: value.overflow,
            scroll_wheel: value.scroll_wheel,
            show_overflow_controls: value.show_overflow_controls,
            overflow_style: value.overflow_style,
            overflow_hover_style: value.overflow_hover_style,
            overflow_labels: value.overflow_labels,
            position_label: value.position_label,
            empty_text: value.empty_text,
            empty_text_style: value.empty_text_style,
            scroll_offset: value.scroll_offset,
            scroll_override: None,
            previous_selected: value.selected,
            width_lock: None,
            pending_swap: None,
            show_file_icons: value.show_file_icons,
            file_icon_style: value.file_icon_style,
            file_icon_palette: value.file_icon_palette,
            file_icon_overrides: value.file_icon_overrides,
            bar_id: value.bar_id,
            drag_group: value.drag_group,
            drop_area: value.drop_area,
            draggable: value.draggable,
            drag_preview: value.drag_preview,
            reorder_mode: value.reorder_mode,
            drag_threshold: value.drag_threshold,
            on_select: value.on_select,
            transfer_select: value.transfer_select,
            transfer_select_id: value.selection.callback,
            on_action: value.on_action,
            on_close: value.on_close,
            on_reorder: value.on_reorder,
            on_transfer: value.on_transfer,
            on_drag_start: value.on_drag_start,
            on_drag_end: value.on_drag_end,
            on_drag_outside: value.on_drag_outside,
            on_click: value.on_click,
            on_context_menu: value.on_context_menu,
            on_key: value.on_key,
            disabled: value.disabled,
            disabled_style: value.disabled_style,
            focusable: value.focusable,
            tab_stop: value.tab_stop,
            on_focus: value.on_focus,
            on_blur: value.on_blur,
        }
    }
}
