use super::id::NodeId;
use super::iter::NodeDfsIter;
use super::kind::{NodeKind, SecondaryPress, WidgetNode};
use super::overlay::{OverlayClick, OverlayRoot, ScrollbarAxis, ScrollbarTarget, ScrollbarZone};
use crate::app::input::focus_group::{BoundFocusGroup, FocusGroupDispatch};
use crate::core::element::Key;
use crate::core::event::{KeyMods, MouseButton};
use crate::style::{Edge, Rect, Theme};
use crate::utils::arena::Arena;
use crate::utils::scrollbar::ScrollbarMetrics;
use crate::widgets::internal::{FrameJoinOverlap, RememberedScrollAnchor, compute_frame_geometry};
use crate::widgets::{DecorationPlacement, SingleDocSelection};
#[cfg(feature = "diff-view")]
use crate::widgets::{DiffLineClickConfig, DiffPane};
#[cfg(feature = "terminal")]
use crate::widgets::{MouseEncoding, MouseMode};

use rustc_hash::FxHashMap;
use std::cell::RefCell;
use std::collections::hash_map::Entry;
use std::rc::Rc;
use web_time::Instant;

thread_local! {
    static DEFAULT_ACTIVE_THEME: Rc<Theme> = Rc::new(Theme::default());
}

fn default_active_theme() -> Rc<Theme> {
    DEFAULT_ACTIVE_THEME.with(Rc::clone)
}

/// A terminal forwarding mouse reports in SGR-pixels encoding: the one reader of the sub-cell
/// position, and so the one reason to ask the host for pixel reports.
#[cfg(feature = "terminal")]
fn kind_forwards_pixel_mouse(kind: &NodeKind) -> bool {
    matches!(kind, NodeKind::Terminal(terminal)
        if terminal.mouse_mode.mode != MouseMode::None
            && terminal.mouse_mode.encoding == MouseEncoding::SgrPixels
            && terminal.on_mouse_forward.is_some())
}

fn node_kind_has_spinners(kind: &NodeKind) -> bool {
    match kind {
        NodeKind::Spinner(node) => node.auto_frame && node.spinner_style.animated(),
        NodeKind::DraggableTabBar(tab_bar) => tab_bar.tabs.iter().any(|tab| {
            tab.leading
                .as_ref()
                .is_some_and(|leading| leading.has_animated_spinner())
        }),
        NodeKind::List(list) => list.items.has_spinners(),
        _ => false,
    }
}

/// Layered containers share their occlusion policy across pointer and scrollbar routing.
fn layered_container_passthrough(kind: &NodeKind) -> Option<bool> {
    match kind {
        NodeKind::Canvas(canvas) => Some(canvas.passthrough),
        NodeKind::ZStack(zstack) => Some(zstack.passthrough),
        _ => None,
    }
}

fn node_kind_has_animated_scroll(kind: &NodeKind) -> bool {
    match kind {
        NodeKind::ScrollView(node) => {
            node.smooth_scroll.is_animating() || node.wheel_scroll.is_animating()
        }
        NodeKind::TextArea(node) => node.smooth_scroll.is_animating(),
        NodeKind::DocumentView(node) => node.smooth_scroll.is_animating(),
        _ => false,
    }
}

fn node_kind_animated_effect_interval(kind: &NodeKind) -> Option<std::time::Duration> {
    match kind {
        NodeKind::EffectScope(scope) => scope.animation_interval(),
        NodeKind::DraggableTabBar(bar) => bar
            .animated_effect_interval()
            .into_iter()
            .chain(bar.label_clocks.interval())
            .min(),
        NodeKind::AsciiCanvas(canvas) => canvas.clock.as_ref()?.interval.get(),
        NodeKind::Text(text) => text.label_clock.interval(),
        NodeKind::Tabs(tabs) => tabs.animated_effect_interval(),
        NodeKind::List(list) => list.animated_effect_interval(),
        NodeKind::Table(table) => table.animated_effect_interval(),
        _ => None,
    }
}

fn node_kind_tracks_animated_effects(kind: &NodeKind) -> bool {
    match kind {
        // Marquees can start or stop during a paint without reconciling the widget.
        NodeKind::DraggableTabBar(bar) if bar.label_presentation.tracks_animation() => true,
        NodeKind::AsciiCanvas(canvas) => canvas.clock.is_some(),
        NodeKind::Text(text) => text.presentation.tracks_animation(),
        _ => node_kind_animated_effect_interval(kind).is_some(),
    }
}

/// Resolved once per rendered tree; ambiguous panel registrations deliberately have no owner.
#[derive(Clone, Default)]
struct TabDropAreas {
    owners: FxHashMap<NodeId, Option<NodeId>>,
    targets: Vec<NodeId>,
}

/// A realized UI node (post-layout, ready for event routing/rendering).
#[derive(Clone)]
pub(crate) struct Node {
    /// Stable id.
    pub id: NodeId,
    /// Optional user-provided key.
    pub key: Option<Key>,
    /// Optional app-authored identity for automation.
    pub(crate) automation_id: Option<crate::automation::AutomationId>,
    /// Semantic role override carried by a composite widget.
    pub(crate) semantic_role: Option<crate::automation::SemanticRole>,
    /// Accessible-name override carried by a composite widget.
    pub(crate) semantic_name: Option<std::sync::Arc<str>>,
    /// Defaults and validation state supplied by the widget or a surrounding field.
    pub(crate) semantic_detail: Option<std::rc::Rc<crate::core::element::SemanticDetail>>,
    /// Selection-state override carried by a composite widget.
    pub(crate) semantic_selected: Option<bool>,
    /// Expansion-state override carried by a composite widget.
    pub(crate) semantic_expanded: Option<bool>,
    /// 1-based hierarchical level override carried by a composite widget.
    pub(crate) semantic_level: Option<usize>,
    /// Live-region politeness override.
    pub(crate) semantic_live: Option<crate::automation::SemanticLive>,
    /// Whether semantic output must redact this node's value.
    pub(crate) semantic_hidden: bool,
    pub(crate) semantic_value_sensitive: bool,
    /// Whether pointer presses may acquire focus in this subtree.
    pub pointer_focus: bool,
    pub(crate) focus_cursor: bool,
    /// Whether this node has a [`FocusGroup`](crate::FocusGroup) attached in [`NodeTree::focus_groups`].
    pub(crate) has_focus_group: bool,
    pub(crate) pointer_shape: Option<crate::style::PointerShape>,
    /// What this node offers when dragged out of the app.
    pub(crate) host_drag: Option<crate::dnd::HostDragSource>,
    #[cfg(feature = "devtools")]
    pub(crate) layout_sample: Option<crate::devtools::inspect::LayoutSample>,
    /// Layout rectangle.
    pub rect: Rect,
    /// Parent node.
    pub parent: Option<NodeId>,
    /// Children node ids.
    pub children: Vec<NodeId>,
    /// Node kind.
    pub kind: NodeKind,
    /// Internal mark used for sweep.
    pub epoch: u32,
    /// Set on subtrees retained purely to play an exit animation.
    ///
    /// An inert subtree is skipped by hit-testing, focusable collection, and key routing. It is
    /// no longer described by the application, so its callbacks may close over a component scope
    /// that has already been dropped; refusing input is what makes retention safe.
    pub inert: bool,
    /// Retained portal content whose trigger is clipped out of view.
    pub(crate) portal_suppressed: bool,
    /// Active theme at the point this node was reconciled.
    active_theme: Rc<Theme>,
}

/// Whether `collect_focusables` is visiting the node it was seeded with.
///
/// The seed is always descended into: a `Contain` scope only stops traversal
/// when it is encountered *below* the seed. A `Contain` seed is additionally
/// never collected - a pane's boundary node belongs to the enclosing ring
/// rather than its own.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CollectRoot {
    Yes,
    No,
}

/// Whether nested `FocusScope::Contain` panes block traversal.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ScopeMode {
    /// Stop at nested panes - the ring used for Tab traversal.
    Opaque,
    /// Descend through panes - used to pick a default focus target.
    Transparent,
}

impl Node {
    pub fn focus_scope(&self) -> crate::widgets::FocusScope {
        self.kind.focus_scope()
    }

    /// Returns true if this node can receive focus.
    ///
    /// A disabled widget is never focusable: it cannot act on a key, so parking focus on it
    /// would strand keyboard users on a dead stop. Neither is an [`inert`](Self::inert) one: it
    /// is retained only to finish an exit animation, its callbacks may close over a scope that is
    /// gone, and a successor may already carry its key. The rules live here rather than in each
    /// widget's [`WidgetNode::is_focusable`] or at each focus-resolution site so that neither a
    /// new widget nor a new focus path can forget them.
    pub fn is_focusable(&self) -> bool {
        !self.inert
            && !self.portal_suppressed
            && !self.kind.is_disabled()
            && self.kind.is_focusable()
    }

    /// Committed value, limits and step of a text field that edits a number.
    pub(crate) fn numeric_range(&self) -> Option<crate::automation::SemanticRange> {
        self.semantic_detail.as_ref()?.range
    }

    /// Returns true if this node participates in Tab traversal.
    ///
    /// Disabled and inert widgets are excluded for the same reasons as [`Self::is_focusable`].
    pub fn is_tab_stop(&self) -> bool {
        !self.inert
            && !self.portal_suppressed
            && !self.kind.is_disabled()
            && self.kind.is_tab_stop()
    }

    pub(crate) fn on_focus_callback(&self) -> Option<&crate::callback::Callback<()>> {
        self.kind.on_focus_callback()
    }

    pub(crate) fn on_blur_callback(&self) -> Option<&crate::callback::Callback<()>> {
        self.kind.on_blur_callback()
    }

    /// Returns true if this node has primary-button behavior.
    pub fn has_on_click(&self) -> bool {
        self.kind.has_on_click()
    }

    fn matches_hit_test(&self, x: i16, y: i16, primary: bool) -> bool {
        let refinement = if primary {
            self.kind.primary_hit_test_refinement(x, y, self.rect)
        } else {
            self.kind.hit_test_refinement(x, y, self.rect)
        };
        refinement.unwrap_or_else(|| self.is_interactive())
    }

    /// Returns true if this node is an enabled `MouseRegion` with `click_through` set.
    pub(crate) fn is_click_through_mouse_region(&self) -> bool {
        matches!(
            &self.kind,
            NodeKind::MouseRegion(region) if region.enabled && region.click_through
        )
    }

    /// Returns true if this node has a pointer-move handler.
    pub fn has_on_mouse_move(&self) -> bool {
        self.kind.has_on_mouse_move()
    }

    /// Returns true if this node can be targeted by hit-testing.
    pub fn is_interactive(&self) -> bool {
        self.is_focusable() || self.has_on_click()
    }

    /// Returns true if this node should show hover feedback.
    /// A node is hoverable if it has `on_click` or defines non-empty hover styles.
    pub fn is_hoverable(&self) -> bool {
        self.kind.is_hoverable_for_theme(self.active_theme())
    }

    /// Returns true if entering or leaving hover on this node changes what is painted.
    /// Nodes that are hoverable only because they accept clicks return false.
    pub fn hover_affects_paint(&self) -> bool {
        self.kind.hover_affects_paint(self.active_theme())
    }

    /// Active theme for render-time style-slot resolution.
    pub(crate) fn active_theme(&self) -> &Theme {
        &self.active_theme
    }

    /// Retain the scoped theme as a cache input without copying its palette.
    pub(crate) fn shared_active_theme(&self) -> &Rc<Theme> {
        &self.active_theme
    }

    pub(crate) fn set_active_theme(&mut self, theme: Rc<Theme>) {
        self.active_theme = theme;
    }

    pub(crate) fn blank(id: NodeId) -> Self {
        Self {
            id,
            key: None,
            #[cfg(feature = "devtools")]
            layout_sample: None,
            automation_id: None,
            semantic_role: None,
            semantic_name: None,
            semantic_detail: None,
            semantic_selected: None,
            semantic_expanded: None,
            semantic_level: None,
            semantic_live: None,
            semantic_hidden: false,
            semantic_value_sensitive: false,
            pointer_focus: true,
            focus_cursor: false,
            has_focus_group: false,
            pointer_shape: None,
            host_drag: None,
            rect: Rect::default(),
            parent: None,
            children: Vec::new(),
            kind: NodeKind::Text(crate::widgets::internal::TextNode::default()),
            epoch: 0,
            inert: false,
            portal_suppressed: false,
            active_theme: default_active_theme(),
        }
    }

    pub(crate) fn reset_for_reuse(&mut self, id: NodeId) {
        self.id = id;
        self.key = None;
        #[cfg(feature = "devtools")]
        {
            self.layout_sample = None;
        }
        self.automation_id = None;
        self.semantic_role = None;
        self.semantic_name = None;
        self.semantic_detail = None;
        self.semantic_selected = None;
        self.semantic_expanded = None;
        self.semantic_level = None;
        self.semantic_live = None;
        self.semantic_hidden = false;
        self.semantic_value_sensitive = false;
        self.pointer_focus = true;
        self.focus_cursor = false;
        self.has_focus_group = false;
        self.pointer_shape = None;
        self.host_drag = None;
        self.parent = None;
        self.rect = Rect::default();
        self.children.clear();
        self.kind = NodeKind::Text(crate::widgets::internal::TextNode::default());
        self.epoch = 0;
        self.inert = false;
        self.portal_suppressed = false;
        self.active_theme = default_active_theme();
    }

    pub(crate) fn reset_for_free(&mut self) {
        // Arena slots may stay unused indefinitely. Release widget payloads and live handles
        // when they leave the tree, rather than waiting for another widget to reuse the slot.
        self.reset_for_reuse(self.id);
    }
}

/// A realized tree of nodes.
#[cfg(feature = "diff-view")]
#[derive(Clone)]
struct DiffLineRangePreview {
    node_rects: Vec<Rect>,
    pane: DiffPane,
    start_logical_line: usize,
    end_logical_line: usize,
}

#[derive(Clone)]
pub(crate) struct NodeTree {
    /// Only this pressed control suppresses its indicator. Ancestors still paint real focus.
    pub(crate) hidden_focus: Option<NodeId>,
    pub(crate) motion: crate::MotionPreference,
    /// Root id.
    pub root: NodeId,
    arena: Arena<Node, NodeId>,
    scrollbar_zones_by_x: FxHashMap<i16, Vec<ScrollbarZone>>,
    scrollbar_zones_by_y: FxHashMap<i16, Vec<ScrollbarZone>>,
    scrollbar_zone_vec_pool: Vec<Vec<ScrollbarZone>>,
    overlay_roots: Vec<OverlayRoot>,
    has_hoverables: bool,
    has_pointer_targets: bool,
    has_explicit_pointer_targets: bool,
    has_terminal_pointer_targets: bool,
    has_mouse_move_handlers: bool,
    has_terminal_any_event: bool,
    /// Terminals without a live screen that forward pixel reports; live ones are read on demand.
    has_terminal_pixel_mouse: bool,
    has_terminal_link_hover: bool,
    /// Terminals reading a live screen, so the pre-draw refresh visits only those.
    #[cfg(feature = "terminal")]
    live_terminal_ids: Vec<NodeId>,
    #[cfg(feature = "terminal")]
    pub(crate) host_cursor_style: Option<crate::style::TerminalCursorStyle>,
    live_text_ids: Vec<NodeId>,
    has_spinners: bool,
    spinner_ids: Vec<NodeId>,
    has_animated_widgets: bool,
    animated_widget_ids: Vec<NodeId>,
    has_animated_scrolls: bool,
    animated_scroll_ids: Vec<NodeId>,
    animated_effect_scope_ids: Vec<NodeId>,
    #[cfg(feature = "image")]
    has_animated_images: bool,
    #[cfg(feature = "image")]
    animated_image_ids: Vec<NodeId>,
    epoch: u32,
    session_now: Instant,
    /// Host dimensions used for the last reconciliation.
    last_host_size: Option<(u16, u16)>,
    /// Cached tree-ordered focusable node list, lazily populated on first
    /// `focusables()` call per epoch and cleared in `begin_epoch()`.
    cached_focusables: RefCell<Option<Vec<NodeId>>>,
    /// Opted-in bars tracked during reconciliation, avoiding drag-time tree discovery.
    tab_drop_bar_ids: Vec<NodeId>,
    cached_tab_drop_areas: RefCell<Option<TabDropAreas>>,
    /// Which parents lay their children out apart, while one projection asks about every node.
    children_apart: RefCell<Option<FxHashMap<NodeId, bool>>>,
    /// Last frame's "scrolled to bottom" for keyed `ScrollView`s. Survives node-id
    /// churn when layout reparents the same logical timeline (same `Element::key`).
    pub(crate) scroll_was_at_bottom_by_key: FxHashMap<Key, bool>,
    /// Last frame's anchored viewport position for keyed `ScrollView`s. Used to
    /// preserve the visible child when the same logical scroll view is remounted
    /// under a different layout parent.
    pub(crate) remembered_scroll_anchor_by_key: FxHashMap<Key, RememberedScrollAnchor>,
    /// Last input-driven offset for keyed `ScrollView`s. This bridges the frame
    /// where a component mirrors `on_scroll` into state and remounts the same
    /// logical scroll view under a fresh node id.
    pub(crate) scroll_input_offset_by_key: FxHashMap<Key, usize>,
    /// Realized group roots for state-keyed components. A scope identifies
    /// one mounted instance independently of its element key and parent path.
    pub(crate) movable_groups: FxHashMap<crate::callback::ScopeId, NodeId>,
    /// Focus groups attached to realized nodes, stored out-of-line so `Node` does not grow.
    focus_groups: FxHashMap<NodeId, Rc<BoundFocusGroup>>,
    /// Remembers the last focused item of each focus group across frames.
    pub(crate) focus_group_memory: crate::app::input::focus_group::FocusGroupMemory,
    pub(crate) focus_seek: Option<crate::app::input::focus_group::FocusSeek>,
    /// Lazy scroll scopes whose visible rows fell outside the built range.
    pub(crate) lazy_scroll_scopes: Vec<crate::callback::ScopeId>,
    /// Last input-driven offset for keyed `PanView`s.
    pub(crate) pan_input_offset_by_key: FxHashMap<Key, (i32, i32)>,
    /// Per-child offscreen `DocumentView` states being restored while a keyed
    /// `ScrollView` child is reconciled back into the viewport.
    offscreen_doc_restore_stack: Vec<Vec<SingleDocSelection>>,
    active_theme_stack: Vec<Rc<Theme>>,
    /// Set during deferred click-through delivery so hit testing skips enabled `click_through`
    /// `MouseRegion`s as if they were absent.
    skip_click_through: std::cell::Cell<bool>,
    #[cfg(feature = "diff-view")]
    diff_line_range_preview: Option<DiffLineRangePreview>,
}

impl Default for NodeTree {
    fn default() -> Self {
        Self::new()
    }
}

/// Keep the old lines only for this paint. A hover revalidation can
/// replace the refresh with full damage and discard the comparison.
#[cfg(feature = "terminal")]
#[derive(Debug)]
pub(crate) struct LivePaneDamage {
    pub node: NodeId,
    pub cells: crate::widgets::internal::TerminalDamage,
    pub previous: Option<std::sync::Arc<[Vec<crate::style::Span>]>>,
    pub previous_cursor_col: u16,
}

/// What one pass of [`NodeTree::refresh_live_terminals_detailed`] found.
#[cfg(feature = "terminal")]
#[derive(Debug, Default)]
pub(crate) struct LiveTerminalRefresh {
    /// Whether any live terminal took output since the last refresh.
    pub changed: bool,
    /// Whether cells, cursor, graphics or live labels need host presentation.
    pub visual_changed: bool,
    /// Nodes whose snapshot changed without any cell, cursor or mode mutation.
    pub graphics_only: Vec<NodeId>,
    /// The rows each terminal that moved reported.
    pub damage: Vec<LivePaneDamage>,
    /// Live labels changed since the last refresh.
    pub text_damage: Vec<NodeId>,
}

impl NodeTree {
    pub(crate) fn visible_focus(&self, focused: Option<NodeId>) -> Option<NodeId> {
        focused.filter(|id| Some(*id) != self.hidden_focus)
    }

    /// Roving controls give each option a stable item identity while the active
    /// option passes its focus key (and node) to the pressed sibling on release.
    pub(crate) fn shares_roving_focus(&self, focused: NodeId, hit: NodeId) -> bool {
        if !self.is_valid(focused) || !self.is_valid(hit) {
            return false;
        }
        let active = self.node(focused);
        let pressed = self.node(hit);
        let is_option = |node: &Node| {
            node.semantic_detail
                .as_ref()
                .is_some_and(|d| d.item.is_some())
        };
        active.parent == pressed.parent
            && is_option(active)
            && is_option(pressed)
            && !pressed.kind.is_disabled()
    }

    /// Create an empty tree.
    pub fn new() -> Self {
        Self {
            motion: Default::default(),
            root: NodeId::INVALID,
            arena: Arena::new(),
            scrollbar_zones_by_x: FxHashMap::default(),
            scrollbar_zones_by_y: FxHashMap::default(),
            scrollbar_zone_vec_pool: Vec::new(),
            overlay_roots: Vec::new(),
            has_hoverables: false,
            has_pointer_targets: false,
            has_explicit_pointer_targets: false,
            has_terminal_pointer_targets: false,
            has_mouse_move_handlers: false,
            has_terminal_any_event: false,
            has_terminal_pixel_mouse: false,
            has_terminal_link_hover: false,
            #[cfg(feature = "terminal")]
            live_terminal_ids: Vec::new(),
            #[cfg(feature = "terminal")]
            host_cursor_style: None,
            live_text_ids: Vec::new(),
            has_spinners: false,
            spinner_ids: Vec::new(),
            has_animated_widgets: false,
            animated_widget_ids: Vec::new(),
            has_animated_scrolls: false,
            animated_scroll_ids: Vec::new(),
            animated_effect_scope_ids: Vec::new(),
            #[cfg(feature = "image")]
            has_animated_images: false,
            #[cfg(feature = "image")]
            animated_image_ids: Vec::new(),
            epoch: 0,
            session_now: Instant::now(),
            last_host_size: None,
            hidden_focus: None,
            cached_focusables: RefCell::new(None),
            tab_drop_bar_ids: Vec::new(),
            cached_tab_drop_areas: RefCell::new(None),
            children_apart: RefCell::new(None),
            scroll_was_at_bottom_by_key: FxHashMap::default(),
            remembered_scroll_anchor_by_key: FxHashMap::default(),
            scroll_input_offset_by_key: FxHashMap::default(),
            movable_groups: FxHashMap::default(),
            focus_groups: FxHashMap::default(),
            focus_group_memory: crate::app::input::focus_group::FocusGroupMemory::default(),
            focus_seek: None,
            lazy_scroll_scopes: Vec::new(),
            pan_input_offset_by_key: FxHashMap::default(),
            offscreen_doc_restore_stack: Vec::new(),
            active_theme_stack: vec![default_active_theme()],
            skip_click_through: std::cell::Cell::new(false),
            #[cfg(feature = "diff-view")]
            diff_line_range_preview: None,
        }
    }

    pub(crate) fn skip_click_through(&self) -> bool {
        self.skip_click_through.get()
    }

    pub(crate) fn set_skip_click_through(&self, skip: bool) {
        self.skip_click_through.set(skip);
    }

    /// Run `test` as a press released in place sees the tree. A `click_through` region hands that
    /// press to whatever lies beneath, so hit testing passes over it.
    pub(crate) fn as_plain_click<R>(&self, test: impl FnOnce() -> R) -> R {
        let previous = self.skip_click_through.replace(true);
        let result = test();
        self.skip_click_through.set(previous);
        result
    }

    /// Run `ask`, which tests many nodes of one layout, without going through all the children of a
    /// parent again for each of them.
    pub(crate) fn remembering_children<R>(&self, ask: impl FnOnce() -> R) -> R {
        let previous = self.children_apart.replace(Some(FxHashMap::default()));
        let result = ask();
        self.children_apart.replace(previous);
        result
    }

    /// Whether the children of `parent` follow one another along an axis without overlapping, as in
    /// a stack or list. No child can then cover another.
    fn are_children_apart(&self, parent: NodeId) -> bool {
        if let Some(known) = &*self.children_apart.borrow()
            && let Some(apart) = known.get(&parent)
        {
            return *apart;
        }
        let bounds = self.node(parent).children.iter().filter_map(|child| {
            let shown = self.is_valid(*child).then(|| self.node(*child))?;
            Some(Self::node_hit_bounds(shown)).filter(|bounds| !bounds.is_empty())
        });
        let follows = |start: fn(Rect) -> i16, size: fn(Rect) -> u16| {
            bounds
                .clone()
                .zip(bounds.clone().skip(1))
                .all(|(a, b)| i32::from(start(a)) + i32::from(size(a)) <= i32::from(start(b)))
        };
        let apart = follows(|r| r.y, |r| r.h) || follows(|r| r.x, |r| r.w);
        if let Some(known) = &mut *self.children_apart.borrow_mut() {
            known.insert(parent, apart);
        }
        apart
    }

    /// Record the host dimensions and report a change since the preceding layout.
    pub(crate) fn note_host_size(&mut self, size: (u16, u16)) -> bool {
        self.last_host_size
            .replace(size)
            .is_some_and(|last| last != size)
    }

    pub(crate) fn set_session_now(&mut self, now: Instant) {
        self.session_now = now;
    }

    pub(crate) fn session_now(&self) -> Instant {
        self.session_now
    }

    #[cfg(feature = "diff-view")]
    pub(crate) fn set_diff_line_range_preview(
        &mut self,
        node_id: NodeId,
        pane: DiffPane,
        start_logical_line: usize,
        end_logical_line: usize,
    ) {
        self.diff_line_range_preview = Some(DiffLineRangePreview {
            node_rects: vec![self.node(node_id).rect],
            pane,
            start_logical_line,
            end_logical_line,
        });
    }

    #[cfg(feature = "diff-view")]
    pub(crate) fn update_diff_line_range_preview(
        &mut self,
        node_id: NodeId,
        end_logical_line: usize,
    ) {
        let rect = self.node(node_id).rect;
        if let Some(preview) = self.diff_line_range_preview.as_mut() {
            if !preview.node_rects.contains(&rect) {
                preview.node_rects.push(rect);
            }
            preview.end_logical_line = end_logical_line;
        }
    }

    #[cfg(feature = "diff-view")]
    pub(crate) fn clear_diff_line_range_preview(&mut self) {
        self.diff_line_range_preview = None;
    }

    #[cfg(feature = "diff-view")]
    pub(crate) fn diff_line_range_preview_style(
        &self,
        node_id: NodeId,
        config: &DiffLineClickConfig,
        source_line: usize,
    ) -> Option<crate::style::Style> {
        let preview = self.diff_line_range_preview.as_ref()?;
        if !preview.node_rects.contains(&self.node(node_id).rect) {
            return None;
        }
        let event = config.events_by_source_line.get(source_line).copied()??;
        let start = preview.start_logical_line.min(preview.end_logical_line);
        let end = preview.start_logical_line.max(preview.end_logical_line);
        (event.pane == preview.pane && (start..=end).contains(&event.logical_line))
            .then_some(config.range_overlay)
    }

    pub fn is_valid(&self, id: NodeId) -> bool {
        if id.is_invalid() {
            return false;
        }
        self.arena.is_valid(id)
    }

    pub(crate) fn has_pointer_targets(&self) -> bool {
        self.has_pointer_targets
    }

    /// Pointer-driven all-motion reporting, separate from hover/callback requirements.
    pub(crate) fn needs_pointer_motion(&self, mode: crate::PointerMode) -> bool {
        match mode {
            crate::PointerMode::Disabled => false,
            crate::PointerMode::Terminal => self.has_terminal_pointer_targets,
            crate::PointerMode::Explicit => self.has_explicit_pointer_targets,
            crate::PointerMode::Interactive => self.has_pointer_targets(),
        }
    }

    /// Returns true if any hoverable nodes exist in the tree.
    pub fn has_hoverables(&self) -> bool {
        self.has_hoverables
    }

    /// Returns true if any pointer-move handlers exist in the tree.
    pub fn has_mouse_move_handlers(&self) -> bool {
        self.has_mouse_move_handlers
    }

    /// Returns true if any terminal node requests any-event mouse forwarding.
    pub fn has_terminal_any_event(&self) -> bool {
        #[cfg(feature = "terminal")]
        if self.live_terminal_ids.iter().any(|id| {
            matches!(&self.arena.get(*id).kind, NodeKind::Terminal(terminal)
                if terminal.input_mouse_mode().mode == MouseMode::AnyEvent
                    && terminal.on_mouse_forward.is_some())
        }) {
            return true;
        }
        self.has_terminal_any_event
    }

    /// Returns true if any terminal node forwards mouse reports in SGR-pixels encoding, which only
    /// pixel-precise reports from the host can fill in.
    #[cfg(feature = "terminal")]
    pub(crate) fn has_terminal_pixel_mouse(&self) -> bool {
        // A live screen's child can ask for pixel reports between rebuilds, and the refresh that
        // carries the new mode does not reconcile, so live terminals are read as they are now.
        self.has_terminal_pixel_mouse
            || self
                .live_terminal_ids
                .iter()
                .any(|&id| self.is_valid(id) && kind_forwards_pixel_mouse(&self.node(id).kind))
    }

    /// Returns true if any terminal node can paint modifier-hovered links.
    pub fn has_terminal_link_hover(&self) -> bool {
        self.has_terminal_link_hover
    }

    /// Returns true if any spinner glyphs exist in the tree.
    pub fn has_spinners(&self) -> bool {
        self.has_spinners
    }

    pub fn spinner_ids(&self) -> &[NodeId] {
        &self.spinner_ids
    }

    /// Refresh fixed-allocation live labels before drawing.
    pub(crate) fn refresh_live_texts(&mut self) -> Vec<NodeId> {
        let mut changed = Vec::new();
        for index in 0..self.live_text_ids.len() {
            let id = self.live_text_ids[index];
            if self.is_valid(id)
                && let NodeKind::Text(text) = &mut self.node_mut(id).kind
                && text.refresh_from_source()
            {
                changed.push(id);
            }
        }
        changed
    }

    /// Pull the current snapshot into every terminal reading a live screen.
    ///
    /// Returns whether any of them moved. Called immediately before a draw so a paint-only frame
    /// still shows what the child programs have written since the last one — the whole point of
    /// [`Terminal::screen`](crate::widgets::Terminal::screen).
    #[cfg(all(feature = "terminal", test))]
    pub(crate) fn refresh_live_terminals(&mut self) -> bool {
        self.refresh_live_terminals_detailed().changed
    }

    /// Pull every live terminal up to date, reporting which rows each one changed.
    ///
    /// Damage is consumed here, once per frame, because reading it clears it. Callers that only
    /// want to know whether anything moved use [`refresh_live_terminals`](Self::refresh_live_terminals).
    #[cfg(feature = "terminal")]
    pub(crate) fn refresh_live_terminals_detailed(&mut self) -> LiveTerminalRefresh {
        let text_damage = self.refresh_live_texts();
        let mut refresh = LiveTerminalRefresh {
            changed: !text_damage.is_empty(),
            visual_changed: !text_damage.is_empty(),
            text_damage,
            ..Default::default()
        };
        for index in 0..self.live_terminal_ids.len() {
            let id = self.live_terminal_ids[index];
            if !self.is_valid(id) {
                continue;
            }
            let host_cursor_style = self.host_cursor_style;
            let NodeKind::Terminal(terminal) = &mut self.node_mut(id).kind else {
                continue;
            };
            let previous_cursor_col = terminal.cursor_col;
            let previous = terminal.comparable_lines().then(|| terminal.lines.clone());
            if let Some((damage, graphics_only, visual_changed)) =
                terminal.refresh_from_live_screen(host_cursor_style)
            {
                refresh.changed = true;
                if visual_changed {
                    refresh.visual_changed = true;
                    refresh.damage.push(LivePaneDamage {
                        node: id,
                        cells: damage,
                        previous,
                        previous_cursor_col,
                    });
                }
                if graphics_only {
                    refresh.graphics_only.push(id);
                }
            }
        }
        refresh
    }

    #[cfg(feature = "terminal-images")]
    pub(crate) fn live_terminal_geometry(
        &self,
    ) -> Vec<(NodeId, crate::style::Rect, usize, usize, usize)> {
        self.live_terminal_ids
            .iter()
            .filter_map(|id| {
                if !self.is_valid(*id) {
                    return None;
                }
                let node = self.node(*id);
                match &node.kind {
                    NodeKind::Terminal(terminal) => Some((
                        *id,
                        node.rect,
                        terminal.viewport_rows,
                        terminal.viewport_cols,
                        terminal.scrollback_offset,
                    )),
                    _ => None,
                }
            })
            .collect()
    }

    /// Whether any terminal is reading a live screen a child program can write to at any moment.
    #[cfg(feature = "terminal")]
    pub(crate) fn has_polling_terminals(&self) -> bool {
        self.live_terminal_ids.iter().any(|id| {
            matches!(&self.node(*id).kind, NodeKind::Terminal(terminal)
                if terminal.screen.as_ref().is_some_and(|screen| screen.needs_polling()))
        })
    }

    #[cfg(feature = "terminal")]
    pub(crate) fn set_terminal_mutation_waker(&self, wake: Rc<dyn Fn()>) {
        for id in &self.live_terminal_ids {
            if let NodeKind::Terminal(terminal) = &self.node(*id).kind
                && let Some(screen) = &terminal.screen
            {
                screen.set_mutation_waker(wake.clone());
            }
        }
    }

    /// Returns true if any animated wrapper nodes are currently transitioning.
    pub fn has_animated_widgets(&self) -> bool {
        self.has_animated_widgets
    }

    /// Returns animated wrapper node ids collected during reconciliation.
    pub fn animated_widget_ids(&self) -> &[NodeId] {
        &self.animated_widget_ids
    }

    /// Returns true if any scrollable nodes are currently smooth-scrolling.
    pub fn has_animated_scrolls(&self) -> bool {
        self.has_animated_scrolls
    }

    /// Returns smooth-scrolling node ids collected during reconciliation.
    pub fn animated_scroll_ids(&self) -> &[NodeId] {
        &self.animated_scroll_ids
    }

    /// Returns true if any effect scopes require frame-to-frame animation.
    pub fn has_animated_effect_scopes(&self) -> bool {
        self.animated_effect_scope_interval().is_some()
    }

    /// Returns the smallest requested animation interval among animated effect scopes and items.
    pub fn animated_effect_scope_interval(&self) -> Option<std::time::Duration> {
        self.animated_effect_scope_ids
            .iter()
            .filter_map(|id| {
                self.is_valid(*id)
                    .then(|| &self.node(*id).kind)
                    .and_then(node_kind_animated_effect_interval)
            })
            .min()
    }

    /// Track which animation clocks were visited by a full paint. Region paints can omit
    /// still-visible nodes, so they must not invalidate clocks they didn't visit.
    pub(crate) fn animation_full_paint(&self, phase: crate::widgets::label::FullPaint) {
        for &id in &self.animated_effect_scope_ids {
            if !self.is_valid(id) {
                continue;
            }
            match &self.node(id).kind {
                NodeKind::DraggableTabBar(bar) => bar.label_clocks.full_paint(phase),
                NodeKind::AsciiCanvas(canvas) => {
                    if let Some(clock) = &canvas.clock {
                        clock.full_paint(phase);
                    }
                }
                NodeKind::Text(text) => text.label_clock.full_paint(phase),
                _ => {}
            }
        }
    }

    /// Refresh animated widget tracking after widget ticks mutate animation state.
    pub(crate) fn refresh_animated_widget_activity(&mut self) {
        let mut active_ids = Vec::with_capacity(self.animated_widget_ids.len());
        for id in std::mem::take(&mut self.animated_widget_ids) {
            if !self.is_valid(id) {
                continue;
            }
            if self.node(id).kind.is_animating() {
                active_ids.push(id);
            }
        }
        self.has_animated_widgets = !active_ids.is_empty();
        self.animated_widget_ids = active_ids;
    }

    /// Refresh smooth-scroll tracking after runtime ticks mutate animation state.
    pub(crate) fn refresh_animated_scroll_activity(&mut self) {
        let mut active_ids = Vec::with_capacity(self.animated_scroll_ids.len());
        for id in std::mem::take(&mut self.animated_scroll_ids) {
            if !self.is_valid(id) {
                continue;
            }
            if node_kind_has_animated_scroll(&self.node(id).kind) {
                active_ids.push(id);
            }
        }
        self.has_animated_scrolls = !active_ids.is_empty();
        self.animated_scroll_ids = active_ids;
    }

    /// Mark a node as needing scroll animation ticks after input starts animation.
    pub(crate) fn mark_animated_scroll(&mut self, id: NodeId) {
        if !self.is_valid(id) {
            return;
        }
        self.has_animated_scrolls = true;
        if !self.animated_scroll_ids.contains(&id) {
            self.animated_scroll_ids.push(id);
        }
    }

    /// Refresh animated effect-scope tracking after effect-state changes.
    pub(crate) fn refresh_animated_effect_scope_activity(&mut self) {
        let mut active_ids = Vec::with_capacity(self.animated_effect_scope_ids.len());
        for id in std::mem::take(&mut self.animated_effect_scope_ids) {
            if !self.is_valid(id) {
                continue;
            }
            if node_kind_tracks_animated_effects(&self.node(id).kind) {
                active_ids.push(id);
            }
        }
        self.animated_effect_scope_ids = active_ids;
    }

    /// Returns true if any animated image nodes exist in the tree.
    #[cfg(feature = "image")]
    pub fn has_animated_images(&self) -> bool {
        self.motion.full() && self.has_animated_images
    }

    /// Returns the animated image node ids collected during reconciliation.
    #[cfg(feature = "image")]
    pub fn animated_image_ids(&self) -> &[NodeId] {
        &self.animated_image_ids
    }

    pub(crate) fn epoch(&self) -> u32 {
        self.epoch
    }

    /// Access a node by id.
    pub fn node(&self, id: NodeId) -> &Node {
        self.arena.get(id)
    }

    /// Returns true if `node_id` or any of its ancestors carries the given `key`.
    #[cfg(feature = "devtools")]
    pub fn node_has_ancestor_with_key(&self, node_id: NodeId, key: &str) -> bool {
        let mut cur = Some(node_id);
        while let Some(id) = cur {
            if !self.is_valid(id) {
                break;
            }
            let n = self.node(id);
            if n.key.as_ref().is_some_and(|k| k.as_ref() == key) {
                return true;
            }
            cur = n.parent;
        }
        false
    }

    /// Check whether a single `Frame` node exposes an integrated edge on the given axis.
    ///
    /// Returns `true` when the frame has a drawn border (which covers all edges) or a
    /// `DecorationPlacement::Border` decoration matching one of the `edges`.
    fn frame_has_integrated_edge(
        props: &crate::widgets::internal::FrameNode,
        edges: &[Edge],
    ) -> bool {
        props.has_border()
            || props
                .decorations
                .iter()
                .any(|d| d.placement == DecorationPlacement::Border && edges.contains(&d.edge))
    }

    /// Walk ancestors of `node_id` looking for a `Frame` with an integrated edge matching `edges`.
    fn ancestor_has_integrated_edge(&self, node_id: NodeId, edges: &[Edge]) -> Option<bool> {
        if !self.is_valid(node_id) {
            return None;
        }
        let mut cur = self.node(node_id).parent;
        while let Some(id) = cur {
            if !self.is_valid(id) {
                break;
            }
            let n = self.node(id);
            if let NodeKind::Frame(props) = &n.kind
                && Self::frame_has_integrated_edge(props, edges)
            {
                return Some(true);
            }
            cur = n.parent;
        }
        None
    }

    /// Compute the coordinate of the integrated scrollbar track on the first ancestor `Frame`
    /// that provides one.  `primary`/`fallback` select which edge to prefer (e.g. Right then
    /// Left for vertical scrollbars).  `coord_fn` extracts the coordinate from the body rect.
    fn ancestor_frame_integrated_coord(
        &self,
        mut cur: Option<NodeId>,
        primary: Edge,
        _fallback: Edge,
    ) -> Option<i16> {
        while let Some(id) = cur {
            if !self.is_valid(id) {
                break;
            }
            let n = self.node(id);
            if let NodeKind::Frame(props) = &n.kind {
                let geometry =
                    compute_frame_geometry(props, n.rect, FrameJoinOverlap::default(), true);
                if let Some(coord) = match primary {
                    Edge::Right | Edge::Left => geometry.vscrollbar_track_x,
                    Edge::Top | Edge::Bottom => geometry.hscrollbar_track_y,
                } {
                    return Some(coord);
                }
            }
            cur = n.parent;
        }
        None
    }

    /// Whether some ancestor `Frame` exposes a vertical edge for integrated scrollbars (drawn
    /// border or `DecorationPlacement::Border` on left/right).
    pub fn parent_frame_integrated_v_edge(&self, node_id: NodeId) -> Option<bool> {
        self.ancestor_has_integrated_edge(node_id, &[Edge::Left, Edge::Right])
    }

    /// Whether some ancestor `Frame` exposes a horizontal edge for integrated scrollbars (drawn
    /// border or `DecorationPlacement::Border` on top/bottom).
    pub fn parent_frame_integrated_h_edge(&self, node_id: NodeId) -> Option<bool> {
        self.ancestor_has_integrated_edge(node_id, &[Edge::Top, Edge::Bottom])
    }

    /// X-coordinate of the integrated vertical scrollbar column on the first ancestor `Frame` that
    /// provides one (border or left/right `Border` decoration), if any.
    pub(crate) fn ancestor_frame_integrated_vscrollbar_x(
        &self,
        cur: Option<NodeId>,
    ) -> Option<i16> {
        self.ancestor_frame_integrated_coord(cur, Edge::Right, Edge::Left)
    }

    /// Y-coordinate of the integrated horizontal scrollbar row on the first ancestor `Frame` that
    /// provides one, if any.
    pub(crate) fn ancestor_frame_integrated_hscrollbar_y(
        &self,
        cur: Option<NodeId>,
    ) -> Option<i16> {
        self.ancestor_frame_integrated_coord(cur, Edge::Bottom, Edge::Top)
    }

    /// Returns `true` if any ancestor of `id` is an [`AnimatedNode`] currently running a position
    /// or size motion transition.
    #[cfg(feature = "terminal")]
    pub(crate) fn has_animating_motion_ancestor(&self, id: NodeId) -> bool {
        let mut cur = self.is_valid(id).then(|| self.node(id).parent).flatten();
        while let Some(anc_id) = cur {
            if !self.is_valid(anc_id) {
                break;
            }
            let anc = self.node(anc_id);
            if let NodeKind::Animated(animated) = &anc.kind
                && animated.motion_is_animating()
            {
                return true;
            }
            cur = anc.parent;
        }
        false
    }

    /// Returns `true` if any `Terminal` descendant under `root` deferred an `on_resize` callback
    /// while an ancestor `Animated` motion was in flight.
    #[cfg(feature = "terminal")]
    pub(crate) fn subtree_has_deferred_terminal_resize(&self, root: NodeId) -> bool {
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            if !self.is_valid(id) {
                continue;
            }
            let node = self.node(id);
            if let NodeKind::Terminal(term) = &node.kind
                && term.deferred_resize
            {
                return true;
            }
            stack.extend(node.children.iter().copied());
        }
        false
    }

    /// Mutable access to a node by id.
    pub fn node_mut(&mut self, id: NodeId) -> &mut Node {
        self.arena.get_mut(id)
    }

    pub(crate) fn current_active_theme(&self) -> Rc<Theme> {
        self.active_theme_stack
            .last()
            .cloned()
            .unwrap_or_else(default_active_theme)
    }

    pub(crate) fn push_active_theme(&mut self, theme: Rc<Theme>) {
        self.active_theme_stack.push(theme);
    }

    pub(crate) fn set_base_active_theme(&mut self, theme: Theme) {
        if self.active_theme_stack.is_empty() {
            self.active_theme_stack.push(Rc::new(theme));
        } else {
            self.active_theme_stack[0] = Rc::new(theme);
            self.active_theme_stack.truncate(1);
        }
    }

    pub(crate) fn pop_active_theme(&mut self) {
        if self.active_theme_stack.len() > 1 {
            self.active_theme_stack.pop();
        }
    }

    /// Iterate nodes in depth-first order (root → leaves).
    pub fn iter(&self) -> NodeDfsIter<'_> {
        let mut stack = Vec::new();
        if self.is_valid(self.root) {
            stack.push(self.root);
        }
        NodeDfsIter { tree: self, stack }
    }

    /// Iterate nodes in depth-first order including all overlay subtrees.
    ///
    /// `iter()` only walks nodes reachable from `self.root`; overlays (modals,
    /// portals, popovers) are kept in a parallel `overlay_roots` list and
    /// therefore invisible to it. Use this when a search must consider
    /// overlay descendants — e.g. resolving a focused-key lookup against a
    /// node mounted inside a modal.
    pub fn iter_with_overlays(&self) -> NodeDfsIter<'_> {
        let mut stack = Vec::new();
        // Push overlays first so the main tree is popped (visited) first.
        for root in self.overlay_roots.iter().rev() {
            if self.is_valid(root.id) {
                stack.push(root.id);
            }
        }
        if self.is_valid(self.root) {
            stack.push(self.root);
        }
        NodeDfsIter { tree: self, stack }
    }

    pub(crate) fn register_scrollbar_zone(&mut self, id: NodeId) {
        let zones = {
            let node = self.node(id);
            scrollbar_zones(self, node)
        };
        for zone in zones {
            match zone.axis {
                ScrollbarAxis::Vertical => {
                    let zones = match self.scrollbar_zones_by_x.entry(zone.rect.x) {
                        Entry::Occupied(entry) => entry.into_mut(),
                        Entry::Vacant(entry) => {
                            let zones = self.scrollbar_zone_vec_pool.pop().unwrap_or_default();
                            entry.insert(zones)
                        }
                    };
                    zones.push(zone);
                }
                ScrollbarAxis::Horizontal => {
                    let zones = match self.scrollbar_zones_by_y.entry(zone.rect.y) {
                        Entry::Occupied(entry) => entry.into_mut(),
                        Entry::Vacant(entry) => {
                            let zones = self.scrollbar_zone_vec_pool.pop().unwrap_or_default();
                            entry.insert(zones)
                        }
                    };
                    zones.push(zone);
                }
            }
        }
    }

    /// The scroll target a linked [`Scrollbar`](crate::widgets::Scrollbar) names: the nearest one
    /// with its key, searching outwards from the scrollbar and level by level within each ancestor.
    pub(crate) fn linked_scroll_target(&self, scrollbar: NodeId) -> Option<NodeId> {
        if !self.is_valid(scrollbar) {
            return None;
        }
        let NodeKind::Scrollbar(link) = &self.node(scrollbar).kind else {
            return None;
        };
        let mut searched = scrollbar;
        let mut scope = self.node(scrollbar).parent;
        while let Some(root) = scope.filter(|id| self.is_valid(*id)) {
            let mut queue = std::collections::VecDeque::from([root]);
            while let Some(id) = queue.pop_front() {
                if id == searched || !self.is_valid(id) {
                    continue;
                }
                let node = self.node(id);
                if node.key.as_ref() == Some(&link.target)
                    && matches!(
                        node.kind,
                        NodeKind::ScrollView(_)
                            | NodeKind::List(_)
                            | NodeKind::Table(_)
                            | NodeKind::TextArea(_)
                            | NodeKind::DocumentView(_)
                    )
                {
                    return Some(id);
                }
                queue.extend(node.children.iter().copied());
            }
            searched = root;
            scope = self.node(root).parent;
        }
        None
    }

    /// The view and thumb of a linked scrollbar, or `None` while it has nothing to scroll: its view
    /// is missing, fits, or does not scroll along its axis, or its own track has no room. Such a
    /// scrollbar neither paints nor takes pointer input.
    pub(crate) fn linked_scrollbar(&self, id: NodeId) -> Option<(NodeId, ScrollbarMetrics)> {
        let view = self.linked_scroll_target(id)?;
        let node = self.node(id);
        let NodeKind::Scrollbar(scrollbar) = &node.kind else {
            return None;
        };
        if scrollbar.track(node.rect).is_empty() {
            return None;
        }
        let metrics = self.node(view).scrollbar_metrics(
            scrollbar.axis,
            scrollbar.track_len(node.rect),
            scrollbar.half_cell(),
        )?;
        Some((view, metrics))
    }

    fn is_inactive_scrollbar(&self, id: NodeId) -> bool {
        self.is_valid(id)
            && matches!(self.node(id).kind, NodeKind::Scrollbar(_))
            && self.linked_scrollbar(id).is_none()
    }

    /// The node whose content a scrollbar on `id` scrolls: the linked view for a `Scrollbar`,
    /// and `id` itself for every widget that draws its own.
    pub(crate) fn scrolled_node(&self, id: NodeId) -> NodeId {
        self.linked_scroll_target(id).unwrap_or(id)
    }

    pub(crate) fn scrollbar_target_at(&self, x: i16, y: i16) -> Option<ScrollbarTarget> {
        let vertical = self
            .scrollbar_zones_by_x
            .get(&x)
            // Iterate in reverse to respect z-order (last-registered/top-most first)
            .and_then(|zones| {
                zones.iter().rev().find(|zone| {
                    zone.contains(x, y)
                        && !self.is_inactive_scrollbar(zone.id)
                        && self.scrollbar_zone_visible_at(zone.id, x, y)
                })
            });

        if let Some(zone) = vertical {
            return Some(ScrollbarTarget {
                id: zone.id,
                axis: zone.axis,
            });
        }

        let horizontal = self.scrollbar_zones_by_y.get(&y).and_then(|zones| {
            zones.iter().rev().find(|zone| {
                zone.contains(x, y)
                    && !self.is_inactive_scrollbar(zone.id)
                    && self.scrollbar_zone_visible_at(zone.id, x, y)
            })
        });

        horizontal.map(|zone| ScrollbarTarget {
            id: zone.id,
            axis: zone.axis,
        })
    }

    fn scrollbar_zone_visible_at(&self, target: NodeId, x: i16, y: i16) -> bool {
        if !self.is_valid(target) {
            return false;
        }

        let mut current = target;
        loop {
            let Some(parent_id) = self.node(current).parent else {
                return true;
            };
            if !self.is_valid(parent_id) {
                return false;
            }

            let parent = self.node(parent_id);
            if let Some(passthrough) = layered_container_passthrough(&parent.kind) {
                if !parent.rect.contains(x, y) {
                    return false;
                }

                let top_containing_child = parent.children.iter().rev().copied().find(|child| {
                    if !self.is_valid(*child) || !self.node(*child).rect.contains(x, y) {
                        return false;
                    }
                    let skips_layer =
                        passthrough || self.node_passes_through_layer(*child, TestKind::Hit);
                    !skips_layer
                        || *child == current
                        || self.depth_first_test(*child, x, y, TestKind::Hit).is_some()
                });
                // Passthrough skips paint-only siblings, but an interactive upper subtree
                // still covers the scrollbar just as it covers ordinary pointer targets.
                if top_containing_child != Some(current) {
                    return false;
                }
            }

            current = parent_id;
        }
    }

    pub(crate) fn set_overlay_roots(&mut self, roots: Vec<OverlayRoot>) {
        self.overlay_roots = roots;
    }

    pub(crate) fn overlay_roots(&self) -> &[OverlayRoot] {
        &self.overlay_roots
    }

    pub(crate) fn overlay_roots_mut(&mut self) -> &mut [OverlayRoot] {
        &mut self.overlay_roots
    }

    pub(crate) fn required_inline_overlay_height(&self) -> u16 {
        self.overlay_roots
            .iter()
            .map(|root| root.required_viewport_bottom)
            .max()
            .unwrap_or(0)
    }

    pub(crate) fn top_capturing_overlay(&self) -> Option<&OverlayRoot> {
        self.overlay_roots
            .iter()
            .rev()
            .find(|root| root.captures_focus)
    }

    /// What a click at `(x, y)` lands on in `id`, whatever is drawn over it.
    pub(crate) fn hit_test_within(&self, id: NodeId, x: i16, y: i16) -> Option<NodeId> {
        self.depth_first_test(id, x, y, TestKind::Hit)
    }

    /// Whether focus can move to `id` now. An overlay that captures focus hands it straight back
    /// to its own content, so nothing behind one can take it.
    pub(crate) fn can_take_focus(&self, id: NodeId) -> bool {
        self.is_valid(id) && self.node(id).is_focusable() && !self.is_behind_capturing_overlay(id)
    }

    /// Whether an overlay that captures focus is open and `id` is not in it.
    pub(crate) fn is_behind_capturing_overlay(&self, id: NodeId) -> bool {
        self.top_capturing_overlay()
            .is_some_and(|root| !self.is_descendant(root.id, id))
    }

    /// Whether a click at `(x, y)` goes to something other than `id`, what is inside it or what it
    /// is inside: a layer above, or an overlay that a click elsewhere closes. Decoration that lets
    /// the pointer through covers nothing.
    pub(crate) fn is_covered_at(&self, id: NodeId, x: i16, y: i16) -> bool {
        self.is_pointer_taken_from(id, PointerUse::Click(MouseButton::Left), x, y)
    }

    /// Whether a layer above `id` takes a click at `(x, y)`.
    pub(crate) fn is_drawn_over(&self, id: NodeId, button: MouseButton, x: i16, y: i16) -> bool {
        if button == MouseButton::Left {
            // Pressing and releasing in place passes a click-through region.
            return self.as_plain_click(|| self.is_taken_from(id, x, y, TestKind::Hit));
        }
        self.is_taken_from(id, x, y, TestKind::SecondaryHit(button, KeyMods::NONE))
    }

    /// The node that opens a context menu when `(x, y)` is clicked.
    pub(crate) fn context_menu_target(&self, x: i16, y: i16) -> Option<NodeId> {
        let mut target = self.secondary_hit_test(x, y, MouseButton::Right, KeyMods::NONE);
        while let Some(id) = target {
            let node = self.node(id);
            let opens = match &node.kind {
                NodeKind::MouseRegion(region) => region.on_context_menu.is_some(),
                kind => kind.has_secondary_click(MouseButton::Right, KeyMods::NONE),
            };
            if opens {
                break;
            }
            target = node.parent.filter(|id| self.is_valid(*id));
        }
        target
    }

    /// Whether `pointer` at `(x, y)` goes to something other than `id`, what is inside it or what
    /// it is inside. Follows the hit test the dispatcher uses for that event.
    pub(crate) fn is_pointer_taken_from(
        &self,
        id: NodeId,
        pointer: PointerUse,
        x: i16,
        y: i16,
    ) -> bool {
        let taken = |kind| self.is_taken_from(id, x, y, kind);
        match pointer {
            PointerUse::Click(button) => {
                self.is_drawn_over(id, button, x, y)
                    || self.overlay_consuming_click(id, button, x, y).is_some()
            }
            PointerUse::DragStart => {
                taken(TestKind::Hit)
                    || self
                        .overlay_consuming_click(id, MouseButton::Left, x, y)
                        .is_some()
            }
            PointerUse::DragEnd => taken(TestKind::Hit),
            PointerUse::Wheel => taken(TestKind::Wheel),
            PointerUse::Hover => {
                let node = self.node(id);
                let hover = || taken(TestKind::Hover);
                let motion = || taken(TestKind::MouseMove);
                match (node.is_hoverable(), node.has_on_mouse_move()) {
                    (true, true) => hover() && motion(),
                    (false, true) => motion(),
                    _ => hover(),
                }
            }
        }
    }

    /// The overlay above `id` that consumes a click at `(x, y)` meant for it.
    pub(crate) fn overlay_consuming_click(
        &self,
        id: NodeId,
        button: MouseButton,
        x: i16,
        y: i16,
    ) -> Option<NodeId> {
        let (overlay, action) = self.overlay_click_at(button, x, y, KeyMods::NONE)?;
        let consumes = action != OverlayClick::Dismiss || overlay.can_dismiss();
        let level = |id| self.overlay_roots.iter().position(|root| root.id == id);
        let mut around = Some(id).filter(|id| self.is_valid(*id));
        let mut own_level = None;
        while let Some(id) = around.filter(|_| own_level.is_none()) {
            own_level = level(id);
            around = self.node(id).parent.filter(|id| self.is_valid(*id));
        }
        (consumes && level(overlay.id) > own_level).then_some(overlay.id)
    }

    /// What the overlays do with a press at `(x, y)` before any widget sees it, topmost first.
    pub(crate) fn overlay_click_at(
        &self,
        button: MouseButton,
        x: i16,
        y: i16,
        mods: KeyMods,
    ) -> Option<(&OverlayRoot, OverlayClick)> {
        let left = button == MouseButton::Left;
        let right = button == MouseButton::Right;
        if !left && !right {
            return None;
        }
        for overlay in self.overlay_roots.iter().rev() {
            if !self.is_valid(overlay.id) {
                continue;
            }
            if !self.node(overlay.id).rect.contains(x, y) {
                if overlay.dismiss_policy.dismiss_on_click_outside() {
                    return Some((overlay, OverlayClick::Dismiss));
                }
                if overlay.captures_focus {
                    return Some((overlay, OverlayClick::Block));
                }
                continue;
            }
            let in_copy_zone = overlay.copy_zone.is_some_and(|zone| zone.contains(x, y));
            if overlay.copy_text.is_some() && (right || in_copy_zone) {
                return Some((overlay, OverlayClick::Copy));
            }
            if overlay.on_click.is_some() {
                let action = if left {
                    OverlayClick::Activate
                } else {
                    OverlayClick::Block
                };
                return Some((overlay, action));
            }
            if left && overlay.dismiss_policy.dismiss_on_click_inside() {
                return Some((overlay, OverlayClick::Dismiss));
            }
            if !self.overlay_allows_pointer_passthrough(overlay, x, y, button, mods) {
                return None;
            }
        }
        None
    }

    fn is_taken_from(&self, id: NodeId, x: i16, y: i16, kind: TestKind<'_>) -> bool {
        let is_overlay = |id: NodeId| self.overlay_roots.iter().any(|root| root.id == id);
        let mut inner = id;
        while !is_overlay(inner)
            && let Some(parent) = self.node(inner).parent.filter(|id| self.is_valid(*id))
        {
            if self.is_taken_by_sibling(parent, inner, x, y, kind) {
                return true;
            }
            inner = parent;
        }
        self.overlay_roots
            .iter()
            .rev()
            .take_while(|root| root.id != inner)
            .any(|root| {
                self.overlay_captures_pointer(root, x, y)
                    || self.depth_first_test(root.id, x, y, kind).is_some()
            })
    }

    /// Whether `parent` hands the pointer at `(x, y)` to a child above `child`, or keeps it.
    fn is_taken_by_sibling(
        &self,
        parent: NodeId,
        child: NodeId,
        x: i16,
        y: i16,
        kind: TestKind<'_>,
    ) -> bool {
        let node = self.node(parent);
        if let NodeKind::Splitter(splitter) = &node.kind
            && splitter.handle_at(x, y).is_some()
        {
            return true;
        }
        // Going through a few siblings is cheaper than comparing them all.
        if node.children.len() > 8 && self.are_children_apart(parent) {
            return false;
        }
        let opaque = layered_container_passthrough(&node.kind) == Some(false);
        node.children
            .iter()
            .rev()
            .take_while(|sibling| **sibling != child)
            .filter(|sibling| {
                self.is_valid(**sibling)
                    && Self::node_hit_bounds(self.node(**sibling)).contains(x, y)
                    && !kind.skips(&self.node(**sibling).kind)
                    && !self.overlay_roots.iter().any(|root| root.id == **sibling)
            })
            .any(|sibling| {
                (opaque && !self.node_passes_through_layer(*sibling, kind))
                    || self.depth_first_test(*sibling, x, y, kind).is_some()
            })
    }

    fn test_overlays(&self, x: i16, y: i16, kind: TestKind<'_>) -> OverlayRouting {
        for root in self.overlay_roots.iter().rev() {
            if let Some(hit) = self.depth_first_test(root.id, x, y, kind) {
                return OverlayRouting::Hit(hit);
            }
            if self.overlay_captures_pointer(root, x, y) {
                return OverlayRouting::Blocked;
            }
        }
        OverlayRouting::Miss
    }

    fn overlay_captures_pointer(&self, root: &OverlayRoot, x: i16, y: i16) -> bool {
        match root.captures_pointer {
            crate::overlay::PointerCapture::None => false,
            crate::overlay::PointerCapture::BackdropFullScreen => true,
            crate::overlay::PointerCapture::RectOnly => {
                self.is_valid(root.id) && self.node(root.id).rect.contains(x, y)
            }
        }
    }

    /// Whether an unhandled click may continue to lower overlays at this coordinate.
    pub(crate) fn overlay_allows_pointer_passthrough(
        &self,
        root: &OverlayRoot,
        x: i16,
        y: i16,
        button: crate::core::event::MouseButton,
        mods: crate::core::event::KeyMods,
    ) -> bool {
        let kind = if button == crate::core::event::MouseButton::Left {
            TestKind::Hit
        } else {
            TestKind::SecondaryHit(button, mods)
        };
        !root.captures_focus
            && !self.overlay_captures_pointer(root, x, y)
            && self.depth_first_test(root.id, x, y, kind).is_none()
    }

    /// Return the deepest interactive node at `(x, y)`, respecting overlay layering.
    pub fn hit_test(&self, x: i16, y: i16) -> Option<NodeId> {
        self.do_test(x, y, TestKind::Hit)
    }

    /// The keyed nodes at `(x, y)`, innermost first, each with its rect.
    ///
    /// The node a pointer there would hit and its keyed ancestors, which respects overlays and
    /// skips decoration drawn over content. Where nothing interactive is under the point, the
    /// topmost nodes that hold it instead, so a passive widget (a frame drawn as a drop zone) is
    /// found too.
    pub(crate) fn keyed_at(&self, x: u16, y: u16) -> Vec<(crate::core::element::Key, Rect)> {
        self.nodes_at(x, y)
            .into_iter()
            .filter_map(|id| {
                let node = self.node(id);
                node.key.clone().map(|key| (key, node.rect))
            })
            .collect()
    }

    /// What is offered at `(x, y)` when a drag out of the app begins there: the innermost item or
    /// element that offers something.
    pub(crate) fn host_drag_at(&self, x: u16, y: u16) -> Option<crate::dnd::HostDrag> {
        let (column, row) = (i16::try_from(x).ok()?, i16::try_from(y).ok()?);
        self.nodes_at(x, y).into_iter().find_map(|id| {
            let node = self.node(id);
            let border = self.ancestor_frame_integrated_vscrollbar_x(node.parent);
            node.kind
                .host_drag_at(column, row, node.rect, border)
                .or_else(|| {
                    let source = node.host_drag.as_ref()?;
                    // From the widget's true origin, which can lie off screen when it is scrolled.
                    let (x, y) = node.rect.local_point(x, y);
                    source.offer(crate::dnd::HostDragStart {
                        x,
                        y,
                        width: node.rect.w,
                        height: node.rect.h,
                    })
                })
        })
    }

    /// Whether anything on screen can be dragged out of the app.
    pub(crate) fn offers_host_drag(&self) -> bool {
        self.iter_with_overlays()
            .any(|node| !node.inert && (node.host_drag.is_some() || node.kind.offers_host_drag()))
    }

    /// The nodes at `(x, y)`, innermost first.
    ///
    /// The node a pointer there would hit and its ancestors, which respects overlays and skips
    /// decoration drawn over content. Where nothing interactive is under the point, the topmost
    /// nodes that hold it instead, so a passive widget (a frame drawn as a drop zone) is found
    /// too.
    fn nodes_at(&self, x: u16, y: u16) -> Vec<NodeId> {
        let (Ok(x), Ok(y)) = (i16::try_from(x), i16::try_from(y)) else {
            return Vec::new();
        };
        if let Some(hit) = self.hit_test(x, y) {
            let mut path = Vec::new();
            let mut current = Some(hit);
            while let Some(id) = current {
                path.push(id);
                current = self.node(id).parent;
            }
            return path;
        }
        for root in self.overlay_roots.iter().rev() {
            let path = self.geometric_path(root.id, x, y);
            if !path.is_empty() || self.overlay_captures_pointer(root, x, y) {
                return path;
            }
        }
        if !self.is_valid(self.root) {
            return Vec::new();
        }
        self.geometric_path(self.root, x, y)
    }

    /// What owns `(x, y)` in the app under `base`, by the hit test input goes through.
    ///
    /// `base` is the app's root, which leaves out the DevTools panel drawn over it.
    #[cfg(feature = "devtools")]
    pub(crate) fn inspect_at(&self, base: NodeId, x: u16, y: u16) -> CellOwner {
        let (Ok(x), Ok(y)) = (i16::try_from(x), i16::try_from(y)) else {
            return CellOwner::default();
        };
        for root in self.overlay_roots.iter().rev() {
            if !self.is_valid(root.id) {
                continue;
            }
            let blocks_pointer = self.overlay_captures_pointer(root, x, y);
            let owner = self
                .owner_within(root.id, x, y)
                .or(blocks_pointer.then_some(root.id));
            if let Some(node) = owner {
                return CellOwner {
                    node: Some(node),
                    overlay: Some(root.id),
                    blocks_pointer: blocks_pointer
                        || self
                            .depth_first_test(root.id, x, y, TestKind::Hit)
                            .is_some(),
                    beneath: self.owner_within(base, x, y),
                };
            }
        }
        CellOwner {
            node: self.owner_within(base, x, y),
            ..CellOwner::default()
        }
    }

    /// The node under `start` a click at the point goes to, or the innermost one there when none
    /// takes clicks.
    #[cfg(feature = "devtools")]
    fn owner_within(&self, start: NodeId, x: i16, y: i16) -> Option<NodeId> {
        self.depth_first_test(start, x, y, TestKind::Hit)
            .or_else(|| self.geometric_path(start, x, y).first().copied())
    }

    /// Descend from `start` through the topmost child holding the point, innermost first.
    fn geometric_path(&self, start: NodeId, x: i16, y: i16) -> Vec<NodeId> {
        let usable = |id: NodeId| {
            self.is_valid(id) && {
                let node = self.node(id);
                !node.inert && !node.portal_suppressed && node.rect.contains(x, y)
            }
        };
        let mut path = Vec::new();
        let mut current = usable(start).then_some(start);
        while let Some(id) = current {
            path.push(id);
            current = self
                .node(id)
                .children
                .iter()
                .rev()
                .copied()
                .find(|&child| usable(child));
        }
        path.reverse();
        path
    }

    fn matches_secondary_hit_test(
        &self,
        node: &Node,
        x: i16,
        y: i16,
        button: crate::core::event::MouseButton,
        mods: crate::core::event::KeyMods,
    ) -> bool {
        if !node.kind.has_secondary_click(button, mods) {
            if node.is_click_through_mouse_region() {
                return false;
            }
            return node.matches_hit_test(x, y, true);
        }
        let press = SecondaryPress {
            mouse: crate::core::event::MouseEvent {
                x: x as u16,
                y: y as u16,
                kind: crate::core::event::MouseKind::Down(button),
                mods,
            },
            rect: node.rect,
            parent_border_x: self.ancestor_frame_integrated_vscrollbar_x(node.parent),
        };
        node.kind
            .secondary_hit_test_refinement(press)
            .unwrap_or(true)
    }

    /// Pick targets for this right/middle button without adding them to primary-click participation.
    pub(crate) fn secondary_hit_test(
        &self,
        x: i16,
        y: i16,
        button: crate::core::event::MouseButton,
        mods: crate::core::event::KeyMods,
    ) -> Option<NodeId> {
        self.do_test(x, y, TestKind::SecondaryHit(button, mods))
    }

    /// Hit-test wheel input, skipping regions that explicitly forward it to lower layers.
    pub(crate) fn wheel_test(&self, x: i16, y: i16) -> Option<NodeId> {
        self.do_test(x, y, TestKind::Wheel)
    }

    /// Hit-test additional drop surfaces without making them clickable or focusable.
    pub(crate) fn drop_target_test(&self, x: i16, y: i16, targets: &[NodeId]) -> Option<NodeId> {
        self.do_test(x, y, TestKind::DropTarget(targets))
    }

    /// Resolve a tab bar or its opted-in ancestor body using reconciliation-time registration.
    pub(crate) fn tab_drop_target(&self, x: i16, y: i16) -> Option<(NodeId, bool)> {
        if self.tab_drop_bar_ids.is_empty() {
            return self.hit_test(x, y).and_then(|id| {
                matches!(self.node(id).kind, NodeKind::DraggableTabBar(_)).then_some((id, false))
            });
        }
        let mut cached = self.cached_tab_drop_areas.borrow_mut();
        let areas = cached.get_or_insert_with(|| {
            let mut areas = TabDropAreas::default();
            for &bar_id in &self.tab_drop_bar_ids {
                if !self.is_valid(bar_id) {
                    continue;
                }
                let node = self.node(bar_id);
                let NodeKind::DraggableTabBar(bar) = &node.kind else {
                    continue;
                };
                let Some(key) = &bar.drop_area else { continue };
                let mut parent = node.parent;
                while let Some(id) = parent {
                    let ancestor = self.node(id);
                    if ancestor.key.as_ref() == Some(key) {
                        match areas.owners.entry(id) {
                            Entry::Vacant(entry) => {
                                entry.insert(Some(bar_id));
                                areas.targets.push(id);
                            }
                            Entry::Occupied(mut entry) => {
                                if *entry.get() != Some(bar_id) {
                                    entry.insert(None);
                                }
                            }
                        }
                        break;
                    }
                    parent = ancestor.parent;
                }
            }
            areas
        });
        let hit = self.drop_target_test(x, y, &areas.targets)?;
        if matches!(self.node(hit).kind, NodeKind::DraggableTabBar(_)) {
            return Some((hit, false));
        }
        let mut ancestor = Some(hit);
        while let Some(id) = ancestor {
            if let Some(owner) = areas.owners.get(&id) {
                return owner.map(|bar| (bar, true));
            }
            ancestor = self.node(id).parent;
        }
        None
    }

    /// Give `id` the drag-out source of an element that resolved to it, unless it has its own.
    pub(crate) fn inherit_host_drag(
        &mut self,
        id: NodeId,
        source: Option<crate::dnd::HostDragSource>,
    ) {
        let node = self.node_mut(id);
        if node.host_drag.is_none() {
            node.host_drag = source;
        }
    }

    #[inline]
    pub(crate) fn has_focus_groups(&self) -> bool {
        !self.focus_groups.is_empty()
    }

    #[inline]
    pub(crate) fn focus_group(&self, id: NodeId) -> Option<&crate::core::focus_group::FocusGroup> {
        if !self.is_valid(id) || !self.node(id).has_focus_group {
            return None;
        }
        self.focus_groups.get(&id).map(|bound| &bound.config)
    }

    /// All mounted groups share one dispatch table.
    pub(crate) fn focus_group_dispatch(&self) -> Option<&'static FocusGroupDispatch> {
        self.focus_groups
            .values()
            .next()
            .map(|bound| bound.dispatch)
    }

    pub(crate) fn group_entry(&self, id: NodeId, focused: Option<NodeId>) -> Option<NodeId> {
        (self.focus_groups.get(&id)?.dispatch.entry)(self, id, focused)
    }

    pub(crate) fn set_focus_group(&mut self, id: NodeId, group: Option<Rc<BoundFocusGroup>>) {
        match group {
            Some(group) => {
                if !group.config.remember && !self.focus_group_memory.is_empty() {
                    let node = self.arena.get(id);
                    self.focus_group_memory
                        .forget(id, node.parent, node.key.as_ref());
                }
                self.node_mut(id).has_focus_group = true;
                self.focus_groups.insert(id, group);
            }
            None => {
                if self.node(id).has_focus_group {
                    self.node_mut(id).has_focus_group = false;
                    self.focus_groups.remove(&id);
                }
            }
        }
    }

    pub(crate) fn inherit_focus_group(&mut self, id: NodeId, group: Option<Rc<BoundFocusGroup>>) {
        if group.is_some() && !self.node(id).has_focus_group {
            self.set_focus_group(id, group);
        }
    }

    pub(crate) fn record_focus_group_memory(&mut self, focused: Option<NodeId>) {
        if let Some(dispatch) = self.focus_group_dispatch() {
            (dispatch.record)(self, focused);
        }
    }

    /// Apply what was declared on a wrapper that has no node of its own to its child's node.
    pub(crate) fn inherit_semantics(&mut self, id: NodeId, el: &crate::core::element::Element) {
        let node = self.node_mut(id);
        if el.automation_id.is_some() {
            node.automation_id = el.automation_id.clone();
        }
        if el.semantic_name.is_some() {
            node.semantic_name = el.semantic_name.clone();
        }
        if let Some(outer) = &el.semantic_detail {
            node.semantic_detail = Some(match &node.semantic_detail {
                Some(inner) => std::rc::Rc::new(outer.or(inner)),
                None => outer.clone(),
            });
        }
        node.semantic_role = el.semantic_role.or(node.semantic_role);
        node.semantic_selected = el.semantic_selected.or(node.semantic_selected);
        node.semantic_expanded = el.semantic_expanded.or(node.semantic_expanded);
        node.semantic_level = el.semantic_level.or(node.semantic_level);
        node.semantic_live = el.semantic_live.or(node.semantic_live);
        node.semantic_hidden |= el.semantic_hidden;
        node.semantic_value_sensitive |= el.semantic_value_sensitive;
    }

    pub(crate) fn inherit_pointer_shape(
        &mut self,
        id: NodeId,
        shape: Option<crate::style::PointerShape>,
    ) {
        let Some(shape) = shape else { return };
        let node = self.node_mut(id);
        node.pointer_shape = node.pointer_shape.or(Some(shape));
        self.has_pointer_targets = true;
        self.has_explicit_pointer_targets = true;
    }

    /// Resolve a mouse pointer at a cell, respecting clipping and overlay capture.
    pub fn pointer_shape_at(&self, x: i16, y: i16) -> Option<crate::style::PointerShape> {
        let hit = self.do_test(x, y, TestKind::Pointer)?;
        self.pointer_override(hit)
            .or_else(|| crate::app::pointer::automatic_pointer(self, hit, x, y))
    }

    pub(crate) fn pointer_target_at(&self, x: i16, y: i16) -> Option<NodeId> {
        self.do_test(x, y, TestKind::Pointer)
    }

    /// Closest explicit override on a live node or its ancestors.
    pub(crate) fn pointer_override(&self, start: NodeId) -> Option<crate::PointerShape> {
        let mut current = Some(start);
        while let Some(id) = current {
            let node = self.node(id);
            if let Some(shape) = node.pointer_shape {
                return Some(shape);
            }
            current = node.parent;
        }
        None
    }

    /// Return the deepest hoverable node at `(x, y)`, respecting overlay layering.
    pub fn hover_test(&self, x: i16, y: i16) -> Option<NodeId> {
        self.do_test(x, y, TestKind::Hover)
    }

    /// Return the deepest pointer-move-enabled node at `(x, y)`, respecting overlay/z-order rules.
    pub fn mouse_move_test(&self, x: i16, y: i16) -> Option<NodeId> {
        self.do_test(x, y, TestKind::MouseMove)
    }

    fn do_test(&self, x: i16, y: i16, kind: TestKind<'_>) -> Option<NodeId> {
        if !self.is_valid(self.root) {
            return None;
        }
        match self.test_overlays(x, y, kind) {
            OverlayRouting::Hit(hit) => return Some(hit),
            OverlayRouting::Blocked => return None,
            OverlayRouting::Miss => {}
        }
        self.depth_first_test(self.root, x, y, kind)
    }

    pub(crate) fn is_descendant(&self, root: NodeId, id: NodeId) -> bool {
        if !self.is_valid(root) || !self.is_valid(id) {
            return false;
        }
        let mut current = Some(id);
        while let Some(node_id) = current {
            if node_id == root {
                return true;
            }
            current = self.node(node_id).parent;
        }
        false
    }

    /// Pre-order (document) order of two nodes: ancestors precede descendants, and siblings
    /// follow their parent's child order.
    ///
    /// Node ids are arena slots and get recycled across reconciliations, so their numeric
    /// order says nothing about where nodes sit in the tree.
    pub(crate) fn cmp_tree_order(&self, a: NodeId, b: NodeId) -> std::cmp::Ordering {
        use std::cmp::Ordering;
        if a == b {
            return Ordering::Equal;
        }
        let path = |id: NodeId| {
            let mut path = vec![id];
            let mut current = self.node(id).parent;
            while let Some(parent) = current {
                path.push(parent);
                current = self.node(parent).parent;
            }
            path.reverse();
            path
        };
        let (path_a, path_b) = (path(a), path(b));
        let shared = path_a
            .iter()
            .zip(&path_b)
            .take_while(|(x, y)| x == y)
            .count();
        match (path_a.get(shared), path_b.get(shared)) {
            (None, _) => Ordering::Less,
            (_, None) => Ordering::Greater,
            (Some(&branch_a), Some(&branch_b)) if shared > 0 => {
                let siblings = &self.node(path_a[shared - 1]).children;
                let position = |id| siblings.iter().position(|&child| child == id);
                position(branch_a).cmp(&position(branch_b))
            }
            // Disjoint roots (detached subtrees): no tree position to compare.
            (Some(&branch_a), Some(&branch_b)) => branch_a.index().cmp(&branch_b.index()),
        }
    }

    /// Whether pointer focus acquisition is enabled on `id` and all of its ancestors.
    pub(crate) fn allows_pointer_focus(&self, id: NodeId) -> bool {
        if !self.is_valid(id) {
            return false;
        }
        let mut current = Some(id);
        while let Some(node_id) = current {
            let node = self.node(node_id);
            if !node.pointer_focus {
                return false;
            }
            current = node.parent;
        }
        true
    }

    /// Collect the tab ring for the pane rooted at `root`.
    ///
    /// `root` itself is always descended into, so passing a `FocusScope::Contain`
    /// node yields that pane's own ring. A `Contain` seed is never a member of
    /// the ring it defines: a pane's boundary node belongs to the *enclosing*
    /// ring, and including it here would let inside-the-pane cycling land on the
    /// boundary and leak out of the trap on the next step.
    #[cfg(test)]
    pub(crate) fn focusables_in_subtree(&self, root: NodeId) -> Vec<NodeId> {
        self.focusables_in_subtree_for(root, None)
    }

    pub(crate) fn focusables_in_subtree_for(
        &self,
        root: NodeId,
        focused: Option<NodeId>,
    ) -> Vec<NodeId> {
        if !self.is_valid(root) {
            return Vec::new();
        }
        let mut out = Vec::new();
        self.collect_focusables(root, &mut out, CollectRoot::Yes, ScopeMode::Opaque, focused);
        out
    }

    /// Every tab stop under `root`, descending through `FocusScope::Contain`
    /// panes.
    ///
    /// The overlay-side counterpart of [`Self::focusables_unrestricted`]: used
    /// as the safety valve when a capturing overlay's opaque ring is empty
    /// because every tab stop in it lives inside a pane.
    pub(crate) fn focusables_in_subtree_unrestricted_for(
        &self,
        root: NodeId,
        focused: Option<NodeId>,
    ) -> Vec<NodeId> {
        if !self.is_valid(root) {
            return Vec::new();
        }
        let mut out = Vec::new();
        self.collect_focusables(
            root,
            &mut out,
            CollectRoot::Yes,
            ScopeMode::Transparent,
            focused,
        );
        out
    }

    /// Collect focusable nodes in tree (pre-order) order.
    ///
    /// Nested `FocusScope::Contain` panes are opaque: their contents are *not*
    /// included, so Tab can never tunnel into a pane it cannot Tab back out of.
    /// Focus enters a pane by click, `request_focus`, or an app-level pane-switch
    /// key; once inside, [`Self::focusables_in_subtree`] supplies that pane's ring.
    ///
    /// The result is cached for the current epoch - the first call computes and
    /// stores it; subsequent calls within the same epoch return a clone.
    pub fn focusables(&self) -> Vec<NodeId> {
        if !self.has_focus_groups()
            && let Some(cached) = self.cached_focusables.borrow().as_ref()
        {
            return cached.clone();
        }
        if !self.is_valid(self.root) {
            return Vec::new();
        }
        let mut out = Vec::new();
        self.collect_focusables(
            self.root,
            &mut out,
            CollectRoot::Yes,
            ScopeMode::Opaque,
            None,
        );
        if !self.has_focus_groups() {
            *self.cached_focusables.borrow_mut() = Some(out.clone());
        }
        out
    }

    pub(crate) fn focusables_for(&self, focused: Option<NodeId>) -> Vec<NodeId> {
        if !self.has_focus_groups() && !self.is_inside_empty_local_popover_content(focused) {
            return self.focusables();
        }
        if !self.is_valid(self.root) {
            return Vec::new();
        }
        let mut out = Vec::new();
        self.collect_focusables(
            self.root,
            &mut out,
            CollectRoot::Yes,
            ScopeMode::Opaque,
            focused,
        );
        out
    }

    /// Every tab stop in the tree, descending through `FocusScope::Contain` panes.
    ///
    /// Used only where containment does not apply: picking a default focus target,
    /// and stepping Tab when nothing is focused yet and [`Self::focusables`] is
    /// empty because every tab stop lives inside a pane.
    pub(crate) fn focusables_unrestricted(&self) -> Vec<NodeId> {
        self.focusables_unrestricted_for(None)
    }

    pub(crate) fn focusables_unrestricted_for(&self, focused: Option<NodeId>) -> Vec<NodeId> {
        if !self.is_valid(self.root) {
            return Vec::new();
        }
        let mut out = Vec::new();
        self.collect_focusables(
            self.root,
            &mut out,
            CollectRoot::Yes,
            ScopeMode::Transparent,
            focused,
        );
        out
    }

    fn is_inside_empty_local_popover_content(&self, focused: Option<NodeId>) -> bool {
        let Some(mut child) = focused.filter(|&id| self.is_valid(id)) else {
            return false;
        };
        while let Some(parent) = self.node(child).parent {
            if !self.is_valid(parent) {
                break;
            }
            if let NodeKind::Popover(popover) = &self.node(parent).kind
                && popover.scope == crate::overlay::OverlayScope::Local
                && *popover.content == child
                && self.node(child).rect.is_empty()
            {
                return true;
            }
            child = parent;
        }
        false
    }

    pub(crate) fn hidden_local_popover_content(
        &self,
        id: NodeId,
        focused: Option<NodeId>,
    ) -> Option<NodeId> {
        let NodeKind::Popover(popover) = &self.node(id).kind else {
            return None;
        };
        (popover.scope == crate::overlay::OverlayScope::Local
            && self.is_valid(*popover.content)
            && self.node(*popover.content).rect.is_empty()
            && !focused.is_some_and(|f| self.is_descendant(*popover.content, f)))
        .then_some(*popover.content)
    }

    fn collect_focusables(
        &self,
        id: NodeId,
        out: &mut Vec<NodeId>,
        root: CollectRoot,
        mode: ScopeMode,
        focused: Option<NodeId>,
    ) {
        let node = self.node(id);
        if node.inert
            || node.portal_suppressed
            || node.focus_scope() == crate::widgets::FocusScope::Exclude
        {
            return;
        }
        let is_contain = node.focus_scope() == crate::widgets::FocusScope::Contain;
        if root == CollectRoot::No && mode == ScopeMode::Opaque && is_contain {
            // Only the pane's *contents* are opaque. The boundary node itself
            // belongs to this ring, so a focusable pane stays reachable by Tab.
            if node.is_tab_stop() {
                out.push(id);
            }
            return;
        }
        // A `Contain` seed defines this ring; its boundary node belongs to the
        // *enclosing* ring, so it is never a member of its own.
        if self.has_focus_groups()
            && node.has_focus_group
            && self
                .focus_group(id)
                .is_some_and(|group| group.single_tab_stop)
        {
            if let Some(focused_id) = focused
                && crate::app::input::focus_group::is_member_of_group(self, id, focused_id)
            {
                out.push(focused_id);
            } else if let Some(entry) = self.group_entry(id, focused) {
                out.push(entry);
            } else if node.is_tab_stop() && matches!(node.kind, NodeKind::ScrollView(_)) {
                out.push(id);
            }
            return;
        }
        if !(root == CollectRoot::Yes && is_contain) && node.is_tab_stop() {
            out.push(id);
        }
        let skip_hidden_local_content = self.hidden_local_popover_content(id, focused);
        for &child in &node.children {
            if Some(child) == skip_hidden_local_content {
                continue;
            }
            if self.is_valid(child) {
                self.collect_focusables(child, out, CollectRoot::No, mode, focused);
            }
        }
    }

    /// Notify the tree that a node's kind was just set during reconciliation.
    ///
    /// This incrementally tracks `has_hoverables`, pointer-move listeners,
    /// any-event/link-hover terminals, spinner glyph hosts, and
    /// `has_animated_images` so that
    /// the expensive post-reconciliation `refresh_hoverables()` DFS can be
    /// skipped entirely.
    #[inline]
    pub(crate) fn note_kind_set(&mut self, id: NodeId) {
        *self.cached_tab_drop_areas.get_mut() = None;
        let node = self.arena.get(id);
        if matches!(&node.kind, NodeKind::DraggableTabBar(bar) if bar.drop_area.is_some())
            && !self.tab_drop_bar_ids.contains(&id)
        {
            self.tab_drop_bar_ids.push(id);
        }
        self.has_pointer_targets |= crate::app::pointer::has_pointer_target(node);
        self.has_explicit_pointer_targets |= crate::app::pointer::has_explicit_pointer_target(node);
        self.has_terminal_pointer_targets |= crate::app::pointer::has_terminal_pointer_target(node);
        if !self.has_hoverables && node.is_hoverable() {
            self.has_hoverables = true;
        }
        if !self.has_mouse_move_handlers && node.has_on_mouse_move() {
            self.has_mouse_move_handlers = true;
        }
        #[cfg(feature = "terminal")]
        if !self.has_terminal_any_event
            && matches!(&node.kind, NodeKind::Terminal(terminal)
                if terminal.mouse_mode.mode == MouseMode::AnyEvent && terminal.on_mouse_forward.is_some())
        {
            self.has_terminal_any_event = true;
        }
        #[cfg(feature = "terminal")]
        if !self.has_terminal_pixel_mouse
            && matches!(&node.kind, NodeKind::Terminal(terminal) if terminal.screen.is_none())
            && kind_forwards_pixel_mouse(&node.kind)
        {
            self.has_terminal_pixel_mouse = true;
        }
        #[cfg(feature = "terminal")]
        if !self.has_terminal_link_hover
            && matches!(&node.kind, NodeKind::Terminal(terminal)
                if terminal.on_link_activate.is_some() || terminal.on_link_hover.is_some())
        {
            self.has_terminal_link_hover = true;
        }
        #[cfg(feature = "terminal")]
        if matches!(&node.kind, NodeKind::Terminal(terminal) if terminal.screen.is_some()) {
            self.live_terminal_ids.push(id);
        }
        if matches!(&node.kind, NodeKind::Text(text) if text.source.is_some()) {
            self.live_text_ids.push(id);
        }
        let has_spinner = self.motion.full() && node_kind_has_spinners(&node.kind);
        if !self.has_spinners && has_spinner {
            self.has_spinners = true;
        }
        if has_spinner {
            self.spinner_ids.push(id);
        }
        if node.kind.is_animating() {
            self.has_animated_widgets = true;
            if !self.animated_widget_ids.contains(&id) {
                self.animated_widget_ids.push(id);
            }
        }
        if node_kind_has_animated_scroll(&node.kind) {
            self.has_animated_scrolls = true;
            if !self.animated_scroll_ids.contains(&id) {
                self.animated_scroll_ids.push(id);
            }
        }
        if self.motion.full()
            && node_kind_tracks_animated_effects(&node.kind)
            && !self.animated_effect_scope_ids.contains(&id)
        {
            self.animated_effect_scope_ids.push(id);
        }
        #[cfg(feature = "image")]
        if !self.has_animated_images
            && matches!(&node.kind, NodeKind::Image(image) if image.is_animated())
        {
            self.has_animated_images = true;
        }
        #[cfg(feature = "image")]
        if matches!(&node.kind, NodeKind::Image(image) if image.is_animated()) {
            self.animated_image_ids.push(id);
        }
    }

    pub(crate) fn begin_epoch(&mut self) -> u32 {
        self.lazy_scroll_scopes.clear();
        self.scrollbar_zone_vec_pool
            .extend(self.scrollbar_zones_by_x.drain().map(|(_, mut zones)| {
                zones.clear();
                zones
            }));
        self.scrollbar_zone_vec_pool
            .extend(self.scrollbar_zones_by_y.drain().map(|(_, mut zones)| {
                zones.clear();
                zones
            }));
        self.overlay_roots.clear();
        self.has_hoverables = false;
        self.has_pointer_targets = false;
        self.has_explicit_pointer_targets = false;
        self.has_terminal_pointer_targets = false;
        self.has_mouse_move_handlers = false;
        self.has_terminal_any_event = false;
        self.has_terminal_pixel_mouse = false;
        self.has_terminal_link_hover = false;
        #[cfg(feature = "terminal")]
        self.live_terminal_ids.clear();
        self.live_text_ids.clear();
        self.has_spinners = false;
        self.spinner_ids.clear();
        self.has_animated_widgets = false;
        self.animated_widget_ids.clear();
        self.has_animated_scrolls = false;
        self.animated_scroll_ids.clear();
        self.animated_effect_scope_ids.clear();
        #[cfg(feature = "image")]
        {
            self.has_animated_images = false;
            self.animated_image_ids.clear();
        }
        self.active_theme_stack.truncate(1);
        *self.cached_focusables.borrow_mut() = None;
        self.tab_drop_bar_ids.clear();
        *self.cached_tab_drop_areas.get_mut() = None;
        self.offscreen_doc_restore_stack.clear();
        self.epoch = self.epoch.wrapping_add(1).max(1);
        self.epoch
    }

    pub(crate) fn push_offscreen_doc_restore(&mut self, mut docs: Vec<SingleDocSelection>) {
        docs.reverse();
        self.offscreen_doc_restore_stack.push(docs);
    }

    pub(crate) fn pop_offscreen_doc_restore(&mut self) {
        self.offscreen_doc_restore_stack.pop();
    }

    pub(crate) fn take_next_offscreen_doc_restore(&mut self) -> Option<SingleDocSelection> {
        self.offscreen_doc_restore_stack.last_mut()?.pop()
    }

    pub(crate) fn alloc(&mut self) -> NodeId {
        self.arena.alloc_with(Node::blank, Node::reset_for_reuse)
    }

    /// Put the root into a wrapper keyed `key`, or take it out of one, so that the next reconcile
    /// finds the app's nodes where they are described. They would all be rebuilt otherwise, without
    /// what they hold: scroll positions, selections, a press in progress.
    pub(crate) fn wrap_root(&mut self, wrapped: bool, key: &'static str) {
        let root = self.root;
        if !self.is_valid(root) {
            return;
        }
        let is_wrapper = self
            .node(root)
            .key
            .as_ref()
            .is_some_and(|k| k.as_ref() == key);
        if wrapped && !is_wrapper {
            let wrapper = self.alloc();
            let rect = self.node(root).rect;
            let node = self.node_mut(wrapper);
            node.key = Some(key.into());
            node.kind = NodeKind::ZStack(Default::default());
            node.rect = rect;
            node.parent = None;
            node.children = vec![root];
            self.node_mut(root).parent = Some(wrapper);
            self.root = wrapper;
        } else if !wrapped
            && is_wrapper
            && let Some(&app) = self.node(root).children.first()
            && self.is_valid(app)
        {
            self.node_mut(root).children.remove(0);
            self.node_mut(app).parent = None;
            self.root = app;
        }
    }

    pub(crate) fn sweep(&mut self, current_epoch: u32) {
        self.arena
            .sweep(|node| node.epoch != current_epoch, Node::reset_for_free);
        self.movable_groups
            .retain(|_, id| self.arena.is_valid(*id) && !self.arena.get(*id).inert);
        if !self.focus_groups.is_empty() {
            self.focus_groups
                .retain(|id, _| self.arena.is_valid(*id) && self.arena.get(*id).has_focus_group);
        }
        if !self.focus_group_memory.is_empty() {
            let mut memory = std::mem::take(&mut self.focus_group_memory);
            memory.prune(self);
            self.focus_group_memory = memory;
        }

        if !self.is_valid(self.root) {
            self.root = NodeId::INVALID;
        }
    }

    /// Panic in debug builds when two focusable nodes share the same key.
    ///
    /// Focus restore resolves keys with a tree-wide first match
    /// (`iter_with_overlays().find(...)`), so colliding focusable keys silently
    /// teleport focus. Non-focusable keys stay sibling-scoped for reconcile and
    /// are ignored here, and so are inert nodes: a subtree retained for its exit
    /// animation is invisible to focus, so its successor may reuse its keys.
    #[cfg(debug_assertions)]
    pub(crate) fn assert_unique_focus_keys(&self) {
        use rustc_hash::FxHashSet;

        // `iter_with_overlays` can visit overlay-hosted nodes twice (main DFS +
        // overlay roots). Deduplicate by id before checking keys.
        let mut seen_ids: FxHashSet<NodeId> = FxHashSet::default();
        let mut seen: FxHashMap<&Key, NodeId> = FxHashMap::default();
        for node in self.iter_with_overlays() {
            if !seen_ids.insert(node.id) {
                continue;
            }
            if !node.is_focusable() {
                continue;
            }
            let Some(key) = node.key.as_ref() else {
                continue;
            };
            if let Some(prev) = seen.insert(key, node.id) {
                panic!(
                    "duplicate focusable element key {key}: nodes {prev:?} and {:?} — \
                     focus restore picks the first match and will teleport focus",
                    node.id
                );
            }
        }
    }

    /// Return the first duplicate app-authored automation ID.
    ///
    /// Automation IDs are global to the realized tree, unlike reconciliation
    /// keys. Overlay traversal may reach one node twice, so IDs are checked only
    /// once per realized node. As with focus keys, a subtree retained for its exit
    /// animation does not count: its successor may reuse its IDs.
    pub(crate) fn duplicate_automation_id(&self) -> Option<crate::automation::AutomationId> {
        use rustc_hash::{FxHashMap, FxHashSet};

        let mut seen_nodes: FxHashSet<NodeId> = FxHashSet::default();
        let mut seen: FxHashMap<&crate::automation::AutomationId, NodeId> = FxHashMap::default();
        for node in self.iter_with_overlays() {
            if node.inert || !seen_nodes.insert(node.id) {
                continue;
            }
            let Some(automation_id) = node.automation_id.as_ref() else {
                continue;
            };
            if let Some(previous) = seen.insert(automation_id, node.id) {
                let _ = previous;
                return Some(automation_id.clone());
            }
        }
        None
    }

    fn node_passes_through_layer(&self, id: NodeId, kind: TestKind<'_>) -> bool {
        let node = self.node(id);
        if !node.is_click_through_mouse_region() {
            return false;
        }
        match kind {
            // A region that takes no left drag has no use for a press.
            TestKind::Hit => self.skip_click_through() || !node.has_on_click(),
            TestKind::SecondaryHit(button, mods) => !node.kind.has_secondary_click(button, mods),
            TestKind::Hover => !node.is_hoverable(),
            TestKind::Pointer => !crate::app::pointer::has_pointer_target(node),
            _ => false,
        }
    }

    fn node_hit_bounds(node: &Node) -> Rect {
        if let NodeKind::Frame(props) = &node.kind
            && props.join_frame
            && (props.join_overlap.left || props.join_overlap.top)
        {
            let mut r = node.rect;
            if props.join_overlap.left {
                r.x = r.x.saturating_sub(1);
                r.w = r.w.saturating_add(1);
            }
            if props.join_overlap.top {
                r.y = r.y.saturating_sub(1);
                r.h = r.h.saturating_add(1);
            }
            return r;
        }
        node.rect
    }

    fn depth_first_test(
        &self,
        start: NodeId,
        x: i16,
        y: i16,
        kind: TestKind<'_>,
    ) -> Option<NodeId> {
        let mut stack = vec![TraversalFrame::new(start)];

        while let Some(frame) = stack.last_mut() {
            if !frame.entered {
                frame.entered = true;
                if !self.is_valid(frame.id) {
                    stack.pop();
                    continue;
                }

                let node = self.node(frame.id);
                if node.inert
                    || node.portal_suppressed
                    || !Self::node_hit_bounds(node).contains(x, y)
                    || kind.skips(&node.kind)
                {
                    stack.pop();
                    continue;
                }

                if let Some(passthrough) = layered_container_passthrough(&node.kind) {
                    frame.blocks_self_on_child_miss = !passthrough;
                    let mut containing: Vec<NodeId> = node
                        .children
                        .iter()
                        .rev()
                        .copied()
                        .filter(|child| {
                            self.is_valid(*child)
                                && Self::node_hit_bounds(self.node(*child)).contains(x, y)
                                && !kind.skips(&self.node(*child).kind)
                        })
                        .collect();
                    if frame.blocks_self_on_child_miss {
                        if let Some(first_opaque) = containing
                            .iter()
                            .position(|child| !self.node_passes_through_layer(*child, kind))
                        {
                            containing.truncate(first_opaque + 1);
                        } else {
                            frame.blocks_self_on_child_miss = false;
                        }
                    }
                    frame.children = containing;
                } else if let NodeKind::Splitter(splitter) = &node.kind {
                    // `join_frame` places handles on the shared seam, which can overlap the
                    // trailing edge of the previous pane's rect. Skip pane descent on handle
                    // pixels so hit / hover / drag target the splitter instead of the child.
                    frame.children = if splitter.handle_at(x, y).is_some() {
                        Vec::new()
                    } else {
                        node.children
                            .iter()
                            .rev()
                            .copied()
                            .filter(|child| self.is_valid(*child))
                            .collect()
                    };
                } else {
                    frame.children = node
                        .children
                        .iter()
                        .rev()
                        .copied()
                        .filter(|child| self.is_valid(*child))
                        .collect();
                }
            }

            if frame.next_child < frame.children.len() {
                let child = frame.children[frame.next_child];
                frame.next_child += 1;
                stack.push(TraversalFrame::new(child));
                continue;
            }

            let done = stack.pop().expect("frame must exist");
            if done.blocks_self_on_child_miss
                && !done.children.is_empty()
                && !matches!(kind, TestKind::DropTarget(targets) if targets.contains(&done.id))
            {
                continue;
            }

            if self.is_inactive_scrollbar(done.id) {
                continue;
            }

            let node = self.node(done.id);
            let is_match = match kind {
                TestKind::Hit => {
                    !(self.skip_click_through() && node.is_click_through_mouse_region())
                        && node.matches_hit_test(x, y, true)
                }
                TestKind::Wheel | TestKind::DropTarget(_) => {
                    if matches!(kind, TestKind::DropTarget(targets) if targets.contains(&done.id)) {
                        true
                    } else {
                        node.matches_hit_test(x, y, false)
                    }
                }
                TestKind::SecondaryHit(button, mods) => {
                    self.matches_secondary_hit_test(node, x, y, button, mods)
                }
                TestKind::Hover => {
                    if let Some(hit) = node.kind.hover_test_refinement(x, y, node.rect) {
                        hit && node.is_hoverable()
                    } else {
                        node.is_hoverable()
                    }
                }
                TestKind::Pointer => {
                    node.kind
                        .hit_test_refinement(x, y, node.rect)
                        .unwrap_or(true)
                        && crate::app::pointer::has_pointer_target(node)
                }
                TestKind::MouseMove => {
                    if let Some(hit) = node.kind.hit_test_refinement(x, y, node.rect)
                        && !hit
                    {
                        false
                    } else {
                        node.has_on_mouse_move()
                    }
                }
            };
            if is_match {
                return Some(done.id);
            }
        }

        None
    }

    #[cfg(test)]
    pub(crate) fn assert_tree_sane(&self) {
        use std::collections::HashSet;

        if !self.is_valid(self.root) {
            assert!(
                self.overlay_roots.is_empty(),
                "overlay roots cannot exist when root is invalid"
            );
            return;
        }

        let mut reachable = HashSet::new();
        let mut stack = vec![self.root];
        while let Some(id) = stack.pop() {
            if !self.is_valid(id) || !reachable.insert(id) {
                continue;
            }
            let node = self.node(id);
            assert_eq!(
                node.epoch, self.epoch,
                "reachable root-tree node must be in current epoch"
            );
            let mut seen_children = HashSet::new();
            for &child in &node.children {
                assert!(self.is_valid(child), "node contains invalid child id");
                assert!(
                    seen_children.insert(child),
                    "duplicate child id under same parent"
                );
                let child_node = self.node(child);
                assert_eq!(
                    child_node.parent,
                    Some(id),
                    "child must point back to expected parent"
                );
                stack.push(child);
            }
        }

        for overlay in &self.overlay_roots {
            assert!(self.is_valid(overlay.id), "overlay root id must be valid");
            let overlay_node = self.node(overlay.id);
            assert_eq!(
                overlay_node.epoch, self.epoch,
                "overlay root node must be in current epoch"
            );

            let mut overlay_stack = vec![overlay.id];
            while let Some(id) = overlay_stack.pop() {
                if !self.is_valid(id) || !reachable.insert(id) {
                    continue;
                }
                let node = self.node(id);
                assert_eq!(
                    node.epoch, self.epoch,
                    "reachable overlay node must be in current epoch"
                );
                let mut seen_children = HashSet::new();
                for &child in &node.children {
                    assert!(
                        self.is_valid(child),
                        "overlay subtree contains invalid child id"
                    );
                    assert!(
                        seen_children.insert(child),
                        "duplicate child id under overlay node"
                    );
                    let child_node = self.node(child);
                    assert_eq!(
                        child_node.parent,
                        Some(id),
                        "overlay child must point back to expected parent"
                    );
                    overlay_stack.push(child);
                }
            }
        }

        let mut full_hoverables = false;
        let mut full_pointer_targets = false;
        let mut full_explicit_pointer_targets = false;
        let mut full_terminal_pointer_targets = false;
        let mut full_mouse_move_handlers = false;
        #[cfg(feature = "terminal")]
        let mut full_terminal_any_event = false;
        #[cfg(feature = "terminal")]
        let mut full_terminal_pixel_mouse = false;
        #[cfg(feature = "terminal")]
        let mut full_terminal_link_hover = false;
        #[cfg(feature = "terminal")]
        let mut full_live_terminal_ids = Vec::new();
        let mut full_live_text_ids = Vec::new();
        let mut full_spinners = false;
        let mut full_spinner_ids = Vec::new();
        let mut full_animated_widgets = false;
        let mut full_animated_widget_ids = Vec::new();
        let mut full_animated_scrolls = false;
        let mut full_animated_scroll_ids = Vec::new();
        let mut full_animated_effect_scope_ids = Vec::new();
        #[cfg(feature = "image")]
        let mut full_animated_images = false;
        #[cfg(feature = "image")]
        let mut full_animated_image_ids = Vec::new();

        for node in self.arena.iter_active() {
            if node.epoch != self.epoch {
                continue;
            }
            full_hoverables |= node.is_hoverable();
            full_pointer_targets |= crate::app::pointer::has_pointer_target(node);
            full_explicit_pointer_targets |= crate::app::pointer::has_explicit_pointer_target(node);
            full_terminal_pointer_targets |= crate::app::pointer::has_terminal_pointer_target(node);
            full_mouse_move_handlers |= node.has_on_mouse_move();
            #[cfg(feature = "terminal")]
            {
                full_terminal_any_event |= matches!(&node.kind, NodeKind::Terminal(terminal)
                    if terminal.mouse_mode.mode == MouseMode::AnyEvent && terminal.on_mouse_forward.is_some());
                full_terminal_pixel_mouse |= matches!(&node.kind, NodeKind::Terminal(terminal) if terminal.screen.is_none())
                    && kind_forwards_pixel_mouse(&node.kind);
                full_terminal_link_hover |= matches!(&node.kind, NodeKind::Terminal(terminal)
                    if terminal.on_link_activate.is_some() || terminal.on_link_hover.is_some());
                if matches!(&node.kind, NodeKind::Terminal(terminal) if terminal.screen.is_some()) {
                    full_live_terminal_ids.push(node.id);
                }
            }
            if matches!(&node.kind, NodeKind::Text(text) if text.source.is_some()) {
                full_live_text_ids.push(node.id);
            }
            if self.motion.full() && node_kind_has_spinners(&node.kind) {
                full_spinners = true;
                full_spinner_ids.push(node.id);
            }
            if node.kind.is_animating() {
                full_animated_widgets = true;
                full_animated_widget_ids.push(node.id);
            }
            if node_kind_has_animated_scroll(&node.kind) {
                full_animated_scrolls = true;
                full_animated_scroll_ids.push(node.id);
            }
            if self.motion.full() && node_kind_tracks_animated_effects(&node.kind) {
                full_animated_effect_scope_ids.push(node.id);
            }
            #[cfg(feature = "image")]
            {
                if matches!(&node.kind, NodeKind::Image(image) if image.is_animated()) {
                    full_animated_images = true;
                    full_animated_image_ids.push(node.id);
                }
            }
        }

        let assert_same_id_set = |actual: &[NodeId], expected: &[NodeId], msg: &str| {
            let mut a: Vec<_> = actual.iter().map(|id| (id.index, id.generation)).collect();
            let mut b: Vec<_> = expected
                .iter()
                .map(|id| (id.index, id.generation))
                .collect();
            a.sort_unstable();
            b.sort_unstable();
            assert_eq!(a, b, "{msg}");
        };

        assert_same_id_set(
            &self.live_text_ids,
            &full_live_text_ids,
            "live text index must match full scan",
        );
        assert_eq!(
            self.has_pointer_targets, full_pointer_targets,
            "incremental pointer targets must match full scan"
        );
        assert_eq!(
            self.has_explicit_pointer_targets, full_explicit_pointer_targets,
            "incremental explicit pointer targets must match full scan"
        );
        assert_eq!(
            self.has_terminal_pointer_targets, full_terminal_pointer_targets,
            "incremental terminal pointer targets must match full scan"
        );
        assert_eq!(
            self.has_hoverables, full_hoverables,
            "incremental has_hoverables must match full scan"
        );
        assert_eq!(
            self.has_mouse_move_handlers, full_mouse_move_handlers,
            "incremental has_mouse_move_handlers must match full scan"
        );
        #[cfg(feature = "terminal")]
        assert_eq!(
            self.has_terminal_any_event, full_terminal_any_event,
            "incremental has_terminal_any_event must match full scan"
        );
        #[cfg(feature = "terminal")]
        assert_eq!(
            self.has_terminal_pixel_mouse, full_terminal_pixel_mouse,
            "incremental has_terminal_pixel_mouse must match full scan"
        );
        #[cfg(feature = "terminal")]
        assert_eq!(
            self.has_terminal_link_hover, full_terminal_link_hover,
            "incremental has_terminal_link_hover must match full scan"
        );
        #[cfg(feature = "terminal")]
        assert_same_id_set(
            &self.live_terminal_ids,
            &full_live_terminal_ids,
            "incremental live terminal ids must match full scan",
        );
        assert_eq!(
            self.has_spinners, full_spinners,
            "incremental has_spinners must match full scan"
        );
        assert_same_id_set(
            &self.spinner_ids,
            &full_spinner_ids,
            "incremental spinner ids must match full scan",
        );
        assert_eq!(
            self.has_animated_widgets, full_animated_widgets,
            "incremental has_animated_widgets must match full scan"
        );
        assert_same_id_set(
            &self.animated_widget_ids,
            &full_animated_widget_ids,
            "incremental animated widget ids must match full scan",
        );
        assert_eq!(
            self.has_animated_scrolls, full_animated_scrolls,
            "incremental has_animated_scrolls must match full scan"
        );
        assert_same_id_set(
            &self.animated_scroll_ids,
            &full_animated_scroll_ids,
            "incremental animated scroll ids must match full scan",
        );
        assert_same_id_set(
            &self.animated_effect_scope_ids,
            &full_animated_effect_scope_ids,
            "incremental animated effect scope ids must match full scan",
        );
        #[cfg(feature = "image")]
        assert_eq!(
            self.has_animated_images, full_animated_images,
            "incremental has_animated_images must match full scan"
        );
        #[cfg(feature = "image")]
        assert_same_id_set(
            &self.animated_image_ids,
            &full_animated_image_ids,
            "incremental animated image ids must match full scan",
        );
    }
}

/// Who owns a cell, for the DevTools inspector.
#[cfg(feature = "devtools")]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct CellOwner {
    pub(crate) node: Option<NodeId>,
    /// The root of the overlay `node` is in.
    pub(crate) overlay: Option<NodeId>,
    /// Pointer input there stops at the overlay.
    pub(crate) blocks_pointer: bool,
    /// Who would own the cell without the overlay.
    pub(crate) beneath: Option<NodeId>,
}

#[derive(Clone, Copy)]
enum TestKind<'a> {
    Hit,
    SecondaryHit(crate::core::event::MouseButton, crate::core::event::KeyMods),
    Wheel,
    DropTarget(&'a [NodeId]),
    Hover,
    MouseMove,
    Pointer,
}

impl TestKind<'_> {
    fn skips(self, kind: &NodeKind) -> bool {
        matches!(self, Self::Wheel)
            && matches!(kind, NodeKind::MouseRegion(region) if region.enabled && region.wheel_passthrough)
    }
}

/// What a pointer operation does, which decides the hit test its events go through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PointerUse {
    /// A press and release in place.
    Click(MouseButton),
    /// The press a left drag starts with.
    DragStart,
    /// The point a left drag is released at.
    DragEnd,
    Wheel,
    Hover,
}

#[derive(Clone, Copy)]
enum OverlayRouting {
    Hit(NodeId),
    Blocked,
    Miss,
}

struct TraversalFrame {
    id: NodeId,
    entered: bool,
    children: Vec<NodeId>,
    next_child: usize,
    blocks_self_on_child_miss: bool,
}

impl TraversalFrame {
    fn new(id: NodeId) -> Self {
        Self {
            id,
            entered: false,
            children: Vec::new(),
            next_child: 0,
            blocks_self_on_child_miss: false,
        }
    }
}

pub(crate) fn scrollbar_zones(tree: &NodeTree, node: &Node) -> Vec<ScrollbarZone> {
    let parent_border_x = tree.ancestor_frame_integrated_vscrollbar_x(node.parent);
    let parent_border_y = tree.ancestor_frame_integrated_hscrollbar_y(node.parent);

    node.kind
        .scrollbar_zones(node.id, node.rect, parent_border_x, parent_border_y)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overlay::{DismissPolicy, OverlayLayer, PointerCapture};
    use crate::style::{Color, Style};
    use crate::widgets::internal::SplitterNode;
    use crate::widgets::{Button, MouseRegion, Splitter, SplitterHandleMode};

    #[cfg(feature = "terminal")]
    #[test]
    fn sweeping_terminal_nodes_releases_their_live_screen() {
        use crate::core::element::{Element, ElementKind};
        use crate::style::LayoutConstraints;
        use crate::widgets::{Terminal, TerminalScreen};
        use std::cell::RefCell;
        let screen = Rc::new(RefCell::new(TerminalScreen::new(2, 4, 0)));
        let weak = Rc::downgrade(&screen);
        let element: Element = Terminal::new().screen(screen.clone()).into();
        let ElementKind::Terminal(terminal) = &element.kind else {
            panic!("terminal element");
        };
        let mut tree = NodeTree::new();
        let root = tree.alloc();
        tree.root = root;
        tree.node_mut(root).epoch = 1;
        let child = tree.alloc();
        crate::widgets::internal::reconcile_terminal(
            &mut tree,
            child,
            terminal,
            Rect {
                x: 0,
                y: 0,
                w: 4,
                h: 2,
            },
            &LayoutConstraints::default(),
        );
        drop(element);
        drop(screen);
        assert!(weak.upgrade().is_some());
        tree.sweep(1);
        assert!(
            weak.upgrade().is_none(),
            "free arena slots must not retain terminal screens"
        );
        assert!(!tree.is_valid(child));
    }

    fn overlay_root(id: NodeId, order: u64, captures_pointer: PointerCapture) -> OverlayRoot {
        OverlayRoot {
            id,
            overlay_id: None,
            layer: OverlayLayer::Modal,
            order,
            dismiss_policy: DismissPolicy::None,
            on_dismiss: None,
            on_click: None,
            backdrop: None,
            backdrop_spotlight: Vec::new(),
            chrome: None,
            opacity: 1.0,
            animation: None,
            captures_focus: false,
            auto_focus: false,
            captures_pointer,
            copy_text: None,
            copy_zone: None,
            copy_feedback_active: false,
            required_viewport_bottom: 0,
        }
    }

    #[test]
    fn context_menu_overlay_passthrough_uses_the_pressed_button() {
        use crate::callback::Callback;
        use crate::core::event::MouseButton;
        for button in [MouseButton::Right, MouseButton::Middle] {
            let (mut tree, _) = build_base_tree();
            let id = tree.alloc();
            let region = MouseRegion::new();
            let region = if button == MouseButton::Right {
                region.on_context_menu(Callback::new(|_| {}))
            } else {
                region.on_middle_click(Callback::new(|_| {}))
            };
            tree.node_mut(id).kind = region.into();
            tree.node_mut(id).rect = Rect {
                x: 0,
                y: 0,
                w: 12,
                h: 2,
            };
            let overlay = overlay_root(id, 1, PointerCapture::None);
            let other = if button == MouseButton::Right {
                MouseButton::Middle
            } else {
                MouseButton::Right
            };
            assert!(tree.overlay_allows_pointer_passthrough(
                &overlay,
                1,
                0,
                other,
                crate::core::event::KeyMods::NONE
            ));
            assert!(!tree.overlay_allows_pointer_passthrough(
                &overlay,
                1,
                0,
                button,
                crate::core::event::KeyMods::NONE
            ));
        }
    }

    #[test]
    fn context_menu_gated_drag_overlay_passes_through_without_required_modifiers() {
        use crate::callback::Callback;
        use crate::core::event::{KeyMods, MouseButton};
        let (mut tree, _) = build_base_tree();
        let id = tree.alloc();
        tree.node_mut(id).kind = MouseRegion::new()
            .on_right_drag_start(Callback::new(|_| {}))
            .right_drag_requires_mods(KeyMods::ALT)
            .into();
        tree.node_mut(id).rect = Rect {
            x: 0,
            y: 0,
            w: 12,
            h: 2,
        };
        let overlay = overlay_root(id, 1, PointerCapture::None);
        for (mods, passthrough) in [
            (KeyMods::NONE, true),
            (KeyMods::CTRL, true),
            (KeyMods::ALT, false),
            (
                KeyMods {
                    ctrl: true,
                    ..KeyMods::ALT
                },
                false,
            ),
        ] {
            assert_eq!(
                tree.overlay_allows_pointer_passthrough(&overlay, 1, 0, MouseButton::Right, mods),
                passthrough
            );
        }
    }

    fn build_base_tree() -> (NodeTree, NodeId) {
        let mut tree = NodeTree::new();

        let root_id = tree.alloc();
        tree.root = root_id;
        let base_id = tree.alloc();

        {
            let root = tree.node_mut(root_id);
            root.rect = Rect {
                x: 0,
                y: 0,
                w: 30,
                h: 12,
            };
            root.children = vec![base_id];
        }

        {
            let base = tree.node_mut(base_id);
            base.parent = Some(root_id);
            base.rect = Rect {
                x: 0,
                y: 0,
                w: 30,
                h: 12,
            };
            base.children.clear();
            base.kind = NodeKind::from(Button::new("base"));
        }

        (tree, base_id)
    }

    fn alloc_overlay_button(tree: &mut NodeTree, rect: Rect) -> NodeId {
        let id = tree.alloc();
        let overlay = tree.node_mut(id);
        overlay.parent = None;
        overlay.rect = rect;
        overlay.children.clear();
        overlay.kind = NodeKind::from(Button::new("overlay"));
        id
    }

    fn alloc_overlay_frame(tree: &mut NodeTree, rect: Rect) -> NodeId {
        let id = tree.alloc();
        let overlay = tree.node_mut(id);
        overlay.parent = None;
        overlay.rect = rect;
        overlay.children.clear();
        id
    }

    #[test]
    fn passthrough_canvas_scrollbars_respect_interactive_upper_siblings() {
        for axis in [ScrollbarAxis::Vertical, ScrollbarAxis::Horizontal] {
            let (mut tree, base) = build_base_tree();
            let root = tree.root;
            tree.node_mut(root).kind = NodeKind::Canvas(crate::widgets::internal::CanvasNode {
                passthrough: true,
                ..Default::default()
            });
            let upper = alloc_overlay_button(
                &mut tree,
                Rect {
                    x: 0,
                    y: 0,
                    w: 30,
                    h: 12,
                },
            );
            tree.node_mut(upper).parent = Some(root);
            tree.node_mut(root).children.push(upper);
            let zone = ScrollbarZone {
                id: base,
                axis,
                rect: Rect {
                    x: 5,
                    y: 5,
                    w: 1,
                    h: 1,
                },
            };
            match axis {
                ScrollbarAxis::Vertical => {
                    tree.scrollbar_zones_by_x.insert(5, vec![zone]);
                }
                ScrollbarAxis::Horizontal => {
                    tree.scrollbar_zones_by_y.insert(5, vec![zone]);
                }
            }
            assert!(
                tree.scrollbar_target_at(5, 5).is_none(),
                "interactive upper sibling covers the zone"
            );
            tree.node_mut(upper).kind = NodeKind::Canvas(crate::widgets::internal::CanvasNode {
                passthrough: true,
                ..Default::default()
            });
            assert_eq!(
                tree.scrollbar_target_at(5, 5).unwrap().id,
                base,
                "paint-only upper sibling passes through"
            );
        }
    }

    #[test]
    fn zstack_scrollbars_follow_layered_pointer_routing() {
        for passthrough in [false, true] {
            for axis in [ScrollbarAxis::Vertical, ScrollbarAxis::Horizontal] {
                let (mut tree, base) = build_base_tree();
                let root = tree.root;
                tree.node_mut(root).kind = NodeKind::ZStack(crate::widgets::internal::ZStackNode {
                    passthrough,
                    ..Default::default()
                });
                let zone = ScrollbarZone {
                    id: base,
                    axis,
                    rect: Rect {
                        x: 5,
                        y: 5,
                        w: 1,
                        h: 1,
                    },
                };
                match axis {
                    ScrollbarAxis::Vertical => {
                        tree.scrollbar_zones_by_x.insert(5, vec![zone]);
                    }
                    ScrollbarAxis::Horizontal => {
                        tree.scrollbar_zones_by_y.insert(5, vec![zone]);
                    }
                }
                assert_eq!(tree.scrollbar_target_at(5, 5).unwrap().id, base);
                let rect = tree.node(root).rect;
                let upper = alloc_overlay_button(&mut tree, rect);
                tree.node_mut(upper).parent = Some(root);
                tree.node_mut(root).children.push(upper);
                assert_eq!(tree.hit_test(5, 5), Some(upper));
                assert!(
                    tree.scrollbar_target_at(5, 5).is_none(),
                    "upper button covers scrollbar"
                );

                // A nested passthrough container inherits the same interactivity definition.
                let button = alloc_overlay_button(&mut tree, rect);
                tree.node_mut(button).parent = Some(upper);
                tree.node_mut(upper).kind =
                    NodeKind::Canvas(crate::widgets::internal::CanvasNode {
                        passthrough: true,
                        ..Default::default()
                    });
                tree.node_mut(upper).children.push(button);
                assert_eq!(tree.hit_test(5, 5), Some(button));
                assert!(tree.scrollbar_target_at(5, 5).is_none());

                // An inert child leaves the upper layer paint-only. Only passthrough reaches below.
                tree.node_mut(button).inert = true;
                assert_eq!(tree.hit_test(5, 5), passthrough.then_some(base));
                assert_eq!(
                    tree.scrollbar_target_at(5, 5).map(|target| target.id),
                    passthrough.then_some(base)
                );

                // A zone outside the parent cannot be reached even if its child extends beyond it.
                tree.node_mut(root).rect.w = 5;
                assert!(tree.scrollbar_target_at(5, 5).is_none());
            }
        }
    }

    #[test]
    fn tab_drop_registration_cache_tracks_reconciliation_and_rejects_ambiguous_areas() {
        use crate::core::element::IntoElement;
        use crate::layout::LayoutEngine;
        use crate::widgets::{DraggableTab, DraggableTabBar, VStack};
        let view = |area: &'static str, registration: Option<&'static str>, duplicate: bool| {
            let bar = |name: &str| {
                let mut bar = DraggableTabBar::new().tabs([DraggableTab::new(name)]);
                if let Some(registration) = registration {
                    bar = bar.drop_area(registration);
                }
                bar
            };
            let mut panel = VStack::new().child(bar("First"));
            if duplicate {
                panel = panel.child(bar("Second"));
            }
            panel.child(crate::widgets::Spacer::new()).key(area)
        };
        let mut tree = NodeTree::new();
        let bounds = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 10,
        };
        for area in ["original", "renamed"] {
            LayoutEngine::reconcile_with_focus(
                &mut tree,
                &view(area, Some(area), false),
                bounds,
                None,
            );
            assert!(tree.cached_tab_drop_areas.borrow().is_none());
            let target = tree.tab_drop_target(1, 5).expect("registered body");
            assert!(target.1);
            assert!(matches!(
                tree.node(target.0).kind,
                NodeKind::DraggableTabBar(_)
            ));
            assert_eq!(tree.tab_drop_target(1, 5), Some(target));
            assert_eq!(
                tree.cached_tab_drop_areas
                    .borrow()
                    .as_ref()
                    .unwrap()
                    .owners
                    .len(),
                1
            );
        }
        LayoutEngine::reconcile_with_focus(
            &mut tree,
            &view("renamed", Some("renamed"), true),
            bounds,
            None,
        );
        assert_eq!(
            tree.tab_drop_target(1, 5),
            None,
            "ambiguous body has no owner"
        );
        assert!(
            tree.tab_drop_target(1, 0).is_some(),
            "explicit strip remains a target"
        );
        LayoutEngine::reconcile_with_focus(&mut tree, &view("renamed", None, false), bounds, None);
        assert!(tree.tab_drop_bar_ids.is_empty());
        assert_eq!(tree.tab_drop_target(1, 5), None);
        assert!(tree.tab_drop_target(1, 0).is_some());
        assert!(
            tree.cached_tab_drop_areas.borrow().is_none(),
            "unopted-in apps never populate registration cache"
        );
    }

    #[test]
    fn layered_drop_surfaces_accept_paint_only_children_without_exposing_lower_siblings() {
        for canvas in [false, true] {
            let (mut tree, lower) = build_base_tree();
            let root = tree.root;
            tree.node_mut(root).kind = if canvas {
                NodeKind::Canvas(crate::widgets::internal::CanvasNode {
                    passthrough: false,
                    ..Default::default()
                })
            } else {
                NodeKind::ZStack(crate::widgets::internal::ZStackNode {
                    passthrough: false,
                    ..Default::default()
                })
            };
            let rect = tree.node(root).rect;
            let cover = alloc_overlay_frame(&mut tree, rect);
            tree.node_mut(cover).parent = Some(root);
            tree.node_mut(root).children.push(cover);
            assert_eq!(
                tree.drop_target_test(1, 1, &[lower]),
                None,
                "paint-only upper sibling still occludes the lower drop surface"
            );
            assert_eq!(
                tree.drop_target_test(1, 1, &[root]),
                Some(root),
                "the registered container accepts misses from its own covering child"
            );
            assert_eq!(
                tree.hit_test(1, 1),
                None,
                "ordinary pointer routing stays unchanged"
            );
        }
    }

    #[test]
    fn drop_surfaces_preserve_clipping_inertness_and_overlay_capture() {
        let (mut tree, body) = build_base_tree();
        tree.node_mut(body).kind = NodeKind::Frame(Default::default());
        assert_eq!(tree.hit_test(1, 1), None);
        assert_eq!(tree.drop_target_test(1, 1, &[body]), Some(body));
        tree.node_mut(body).inert = true;
        assert_eq!(tree.drop_target_test(1, 1, &[body]), None);
        tree.node_mut(body).inert = false;
        let root = tree.root;
        tree.node_mut(root).rect.w = 5;
        assert_eq!(tree.drop_target_test(6, 1, &[body]), None);
        tree.node_mut(root).rect.w = 30;
        let overlay = alloc_overlay_frame(
            &mut tree,
            Rect {
                x: 8,
                y: 3,
                w: 10,
                h: 4,
            },
        );
        tree.set_overlay_roots(vec![overlay_root(
            overlay,
            0,
            PointerCapture::BackdropFullScreen,
        )]);
        assert_eq!(tree.drop_target_test(1, 1, &[body]), None);
        tree.set_overlay_roots(Vec::new());
        assert_eq!(tree.drop_target_test(1, 1, &[body]), Some(body));
        assert_eq!(
            tree.hit_test(1, 1),
            None,
            "a drop surface does not become clickable"
        );
    }

    #[test]
    #[cfg(feature = "terminal")]
    fn pointer_shape_inheritance_does_not_register_a_live_terminal_twice() {
        use crate::widgets::{Terminal, TerminalScreen, ThemeProvider};
        use crate::{Element, IntoElement, PointerShape};
        let screen = Rc::new(RefCell::new(TerminalScreen::new(2, 4, 0)));
        let element: Element = ThemeProvider::new(crate::Theme::default())
            .child(Terminal::new().screen(screen))
            .pointer_shape(PointerShape::Grab);
        let mut tree = NodeTree::new();
        crate::layout::LayoutEngine::reconcile_with_focus(
            &mut tree,
            &element,
            Rect {
                x: 0,
                y: 0,
                w: 4,
                h: 2,
            },
            None,
        );
        assert_eq!(tree.live_terminal_ids.len(), 1);
        assert_eq!(tree.pointer_shape_at(0, 0), Some(PointerShape::Grab));
    }

    #[test]
    fn a_drag_out_begins_at_the_point_within_a_widget_partly_off_screen() {
        let (mut tree, base) = build_base_tree();
        tree.node_mut(base).rect = Rect {
            x: -5,
            y: -2,
            w: 30,
            h: 12,
        };
        let seen = std::rc::Rc::new(std::cell::Cell::new(None));
        let record = std::rc::Rc::clone(&seen);
        tree.node_mut(base).host_drag = Some(crate::dnd::HostDragSource::new(move |start| {
            record.set(Some((start.x, start.y)));
            Some(crate::dnd::HostDrag::text("x"))
        }));
        assert!(tree.host_drag_at(1, 3).is_some());
        assert_eq!(seen.get(), Some((6, 5)));
    }

    #[test]
    fn pointer_shapes_respect_overlay_capture_and_z_order() {
        let (mut tree, base) = build_base_tree();
        tree.node_mut(base).pointer_shape = Some(crate::PointerShape::Grab);
        let overlay = alloc_overlay_button(
            &mut tree,
            Rect {
                x: 8,
                y: 3,
                w: 10,
                h: 4,
            },
        );
        tree.node_mut(overlay).pointer_shape = Some(crate::PointerShape::Help);
        tree.set_overlay_roots(vec![overlay_root(
            overlay,
            0,
            PointerCapture::BackdropFullScreen,
        )]);
        assert_eq!(tree.pointer_shape_at(1, 1), None);
        assert_eq!(tree.pointer_shape_at(9, 4), Some(crate::PointerShape::Help));
        tree.set_overlay_roots(vec![overlay_root(overlay, 0, PointerCapture::RectOnly)]);
        assert_eq!(tree.pointer_shape_at(1, 1), Some(crate::PointerShape::Grab));
        tree.set_overlay_roots(Vec::new());
        assert_eq!(tree.pointer_shape_at(9, 4), Some(crate::PointerShape::Grab));
    }

    #[test]
    fn overlay_backdrop_full_screen_blocks_base_hits() {
        let (mut tree, _base_id) = build_base_tree();
        let overlay_id = alloc_overlay_frame(
            &mut tree,
            Rect {
                x: 8,
                y: 3,
                w: 10,
                h: 4,
            },
        );

        tree.set_overlay_roots(vec![overlay_root(
            overlay_id,
            0,
            PointerCapture::BackdropFullScreen,
        )]);

        assert_eq!(tree.hit_test(1, 1), None);
        assert_eq!(tree.hit_test(29, 11), None);
    }

    #[test]
    fn overlay_rect_only_blocks_outside_and_hits_inside() {
        let (mut tree, base_id) = build_base_tree();
        let overlay_id = alloc_overlay_button(
            &mut tree,
            Rect {
                x: 10,
                y: 4,
                w: 6,
                h: 3,
            },
        );

        tree.set_overlay_roots(vec![overlay_root(overlay_id, 0, PointerCapture::RectOnly)]);

        assert_eq!(tree.hit_test(11, 5), Some(overlay_id));
        assert_eq!(tree.hit_test(2, 2), Some(base_id));
    }

    #[test]
    fn overlay_none_does_not_block_base_tree() {
        let (mut tree, base_id) = build_base_tree();
        let overlay_id = alloc_overlay_button(
            &mut tree,
            Rect {
                x: 10,
                y: 4,
                w: 6,
                h: 3,
            },
        );

        tree.set_overlay_roots(vec![overlay_root(overlay_id, 0, PointerCapture::None)]);

        assert_eq!(tree.hit_test(11, 5), Some(overlay_id));
        assert_eq!(tree.hit_test(2, 2), Some(base_id));
    }

    #[test]
    fn join_frame_splitter_prefers_handle_overlapping_pane_rect() {
        let splitter_el = Splitter::vertical()
            .handle_mode(SplitterHandleMode::Border)
            .weights(vec![0.5, 0.5])
            .child(Button::new("left"))
            .child(Button::new("right"));

        let bounds = Rect {
            x: 0,
            y: 0,
            w: 20,
            h: 5,
        };
        let left_rect = Rect {
            x: 0,
            y: 0,
            w: 10,
            h: 5,
        };
        let right_rect = Rect {
            x: 10,
            y: 0,
            w: 10,
            h: 5,
        };
        let handle_rect = Rect {
            x: 9,
            y: 0,
            w: 1,
            h: 5,
        };
        let probe_x = handle_rect.x;
        let probe_y = handle_rect.y + (handle_rect.h as i16 / 2).max(0);
        assert!(
            left_rect.contains(probe_x, probe_y),
            "test expects join_frame handle pixel inside first pane rect"
        );

        let mut tree = NodeTree::new();
        tree.root = NodeId::INVALID;

        let split_id = tree.alloc();
        let left_id = tree.alloc();
        let right_id = tree.alloc();
        tree.root = split_id;

        let mut split_kind = SplitterNode::from(splitter_el);
        split_kind.handle_rects = vec![handle_rect];
        split_kind.pane_sizes = vec![left_rect.w, right_rect.w];

        {
            let n = tree.node_mut(split_id);
            n.rect = bounds;
            n.children = vec![left_id, right_id];
            n.kind = NodeKind::Splitter(split_kind);
        }
        {
            let n = tree.node_mut(left_id);
            n.parent = Some(split_id);
            n.rect = left_rect;
            n.children.clear();
            n.kind = NodeKind::from(Button::new("left"));
        }
        {
            let n = tree.node_mut(right_id);
            n.parent = Some(split_id);
            n.rect = right_rect;
            n.children.clear();
            n.kind = NodeKind::from(Button::new("right"));
        }

        assert_eq!(tree.hit_test(probe_x, probe_y), Some(split_id));
        assert_eq!(tree.hover_test(probe_x, probe_y), Some(split_id));
    }

    #[test]
    fn hover_test_respects_hit_test_refinement() {
        let mut tree = NodeTree::new();
        let region_id = tree.alloc();
        tree.root = region_id;

        let region = tree.node_mut(region_id);
        region.rect = Rect {
            x: 0,
            y: 0,
            w: 4,
            h: 4,
        };
        region.kind = NodeKind::from(
            MouseRegion::new()
                .hover_style(Style::new().bg(Color::Blue))
                .hit_test(|x, y| x == 1 && y == 2),
        );

        assert_eq!(tree.hover_test(1, 2), Some(region_id));
        assert_eq!(tree.hover_test(0, 0), None);
    }

    #[test]
    fn stacked_overlays_respect_top_hit_then_lower_capture() {
        let (mut tree, _base_id) = build_base_tree();

        let bottom_id = alloc_overlay_frame(
            &mut tree,
            Rect {
                x: 7,
                y: 3,
                w: 12,
                h: 4,
            },
        );
        let top_id = alloc_overlay_button(
            &mut tree,
            Rect {
                x: 12,
                y: 5,
                w: 5,
                h: 2,
            },
        );

        tree.set_overlay_roots(vec![
            overlay_root(bottom_id, 0, PointerCapture::BackdropFullScreen),
            overlay_root(top_id, 1, PointerCapture::RectOnly),
        ]);

        assert_eq!(tree.hit_test(2, 2), None);
        assert_eq!(tree.hit_test(13, 5), Some(top_id));
    }
}
