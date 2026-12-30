use crate::app::FocusPolicy;
use crate::app::focus_service::{FocusStackEntry, NotifiedFocus};
#[cfg(feature = "terminal")]
use crate::app::input::drag::TerminalDrag;
use crate::app::input::drag::{
    ClickState, DocumentViewDrag, DragDropDrag, DraggableTabBarDrag, HexAreaDrag, InputDrag,
    ProgressDrag, SliderDrag, SplitterDrag, TextAreaDrag,
};
use crate::app::input::hex_history::HexHistory;
use crate::app::input::scrollbar::ScrollbarDrag;
use crate::app::input::text_area_vim::TextAreaVimState;
use crate::callback::Callback;
use crate::core::element::Key;
use crate::core::event::{MouseButton, MouseKind};
use crate::core::node::{NodeId, NodeKind, NodeTree};
use crate::layout::tag::Tag;
use crate::style::Rect;
use crate::text::editor::TextEditor;
use crate::text::input::TextInput;
use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use web_time::Instant;

/// Dirty level for the current frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum DirtyLevel {
    /// Nothing to re-render.
    #[default]
    None,
    /// Reconcile native terminal graphics without painting cells when the cached plan is valid.
    #[cfg(feature = "terminal")]
    TerminalGraphicsOnly,
    /// Only animated `Image` widgets moved to their next frames, for a host that draws images
    /// itself. Any other change in the same frame makes this [`PaintOnly`](Self::PaintOnly).
    #[cfg(feature = "image")]
    ImageFramesOnly,
    /// Only existing split surfaces' geometry (`origin`, `clip`, `opacity`, `backdrop`) moved on a
    /// multi-surface host. Any other change in the same frame promotes this to
    /// [`PaintOnly`](Self::PaintOnly) or higher.
    SurfaceMotionOnly,
    /// Draw-only update whose sole change is live terminal content, so terminal damage may be
    /// used to repaint just the rows that moved. Any other source in the same frame promotes this
    /// to [`PaintOnly`](Self::PaintOnly).
    #[cfg(feature = "terminal")]
    TerminalPaintOnly,
    /// Only runtime-owned damage and live content changed: spinner frames, and render-resolved
    /// animations whose painted areas are known. They share the retained-frame damage path; any
    /// generic paint invalidates this proof.
    DamagePaintOnly,
    /// Draw-only update (cursor blink, spinner frame, image frame).
    PaintOnly,
    /// Reconcile/layout update without broader side effects.
    LayoutOnly,
    /// Full update (component state/input side effects).
    Full,
}

impl DirtyLevel {
    #[inline]
    pub fn merge(&mut self, other: DirtyLevel) {
        #[cfg(feature = "image")]
        if (*self == Self::ImageFramesOnly || other == Self::ImageFramesOnly)
            && !matches!(*self, Self::None)
            && !matches!(other, Self::None)
            && *self != other
        {
            // New frames still show, painted with the rest.
            let rest = if *self == Self::ImageFramesOnly {
                other
            } else {
                *self
            };
            *self = Self::PaintOnly;
            self.merge(rest);
            return;
        }
        if (*self == Self::SurfaceMotionOnly || other == Self::SurfaceMotionOnly)
            && !matches!(*self, Self::None)
            && !matches!(other, Self::None)
            && *self != other
        {
            let rest = if *self == Self::SurfaceMotionOnly {
                other
            } else {
                *self
            };
            *self = Self::PaintOnly;
            self.merge(rest);
            return;
        }
        if other.rank() > self.rank() {
            *self = other;
        }
    }

    fn rank(self) -> u8 {
        match self {
            Self::None => 0,
            #[cfg(feature = "image")]
            Self::ImageFramesOnly => 1,
            Self::SurfaceMotionOnly => 1,
            #[cfg(feature = "terminal")]
            Self::TerminalGraphicsOnly => 1,
            #[cfg(feature = "terminal")]
            Self::TerminalPaintOnly => 2,
            Self::DamagePaintOnly => 3,
            Self::PaintOnly => 4,
            Self::LayoutOnly => 5,
            Self::Full => 6,
        }
    }

    #[cfg(feature = "terminal")]
    pub fn set_terminal_graphics(&mut self) {
        self.merge(Self::TerminalGraphicsOnly);
    }

    /// Mark a frame whose only change is live terminal content.
    #[cfg(feature = "terminal")]
    #[inline]
    pub fn set_terminal_paint(&mut self) {
        self.merge(DirtyLevel::TerminalPaintOnly);
    }

    #[inline]
    pub fn set_full(&mut self) {
        *self = DirtyLevel::Full;
    }

    #[inline]
    pub fn set_layout(&mut self) {
        self.merge(DirtyLevel::LayoutOnly);
    }

    #[inline]
    pub fn set_paint(&mut self) {
        self.merge(DirtyLevel::PaintOnly);
    }

    #[inline]
    pub fn is_dirty(&self) -> bool {
        !matches!(self, DirtyLevel::None)
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct DirtyTracker {
    level: DirtyLevel,
    immediate_layout: bool,
    // Layout was requested solely for this key. Only its own on_change
    // message can narrow it, and any other work revokes the permission.
    editor_key: Option<(NodeId, u64)>,
    /// Something other than input aimed at the DevTools panel dirtied this frame.
    #[cfg(feature = "devtools")]
    app_work: bool,
    /// Input aimed at the DevTools panel dirtied this frame.
    #[cfg(feature = "devtools")]
    devtools_input: bool,
}

impl DirtyTracker {
    /// Every mark is app work unless it is made inside [`Self::mark_devtools_input`].
    #[inline]
    fn note_app_work(&mut self) {
        self.editor_key = None;
        #[cfg(feature = "devtools")]
        {
            self.app_work = true;
        }
    }

    pub(super) fn note_editor_key(&mut self, id: NodeId, message: u64) {
        debug_assert_eq!(self.level, DirtyLevel::LayoutOnly);
        self.editor_key = Some((id, message));
    }

    pub(super) fn editor_for_message(&self, message: u64) -> Option<NodeId> {
        self.editor_key
            .filter(|&(_, index)| index == message)
            .map(|(id, _)| id)
    }

    pub(super) fn accept_editor_damage(&mut self) {
        debug_assert!(self.editor_key.is_some());
        self.editor_key = None;
        self.level = DirtyLevel::DamagePaintOnly;
    }

    pub fn mark_damage_paint(&mut self) {
        self.note_app_work();
        self.level.merge(DirtyLevel::DamagePaintOnly);
    }

    #[inline]
    pub fn mark_full(&mut self) {
        self.note_app_work();
        self.immediate_layout = true;
        self.level.set_full();
    }

    #[inline]
    pub fn mark_layout(&mut self) {
        self.note_app_work();
        self.immediate_layout = true;
        self.level.set_layout();
    }

    #[inline]
    pub fn mark_paint(&mut self) {
        self.note_app_work();
        self.level.set_paint();
    }

    /// Only animated `Image` widgets moved on. See [`DirtyLevel::ImageFramesOnly`].
    #[cfg(feature = "image")]
    pub fn mark_image_frames(&mut self) {
        self.note_app_work();
        self.level.merge(DirtyLevel::ImageFramesOnly);
    }

    /// Only existing split surfaces' geometry changed. See [`DirtyLevel::SurfaceMotionOnly`].
    pub fn mark_surface_motion(&mut self) {
        self.note_app_work();
        self.level.merge(DirtyLevel::SurfaceMotionOnly);
    }

    #[cfg(feature = "terminal")]
    pub fn mark_terminal_graphics(&mut self) {
        self.note_app_work();
        self.level.set_terminal_graphics();
    }

    /// See [`DirtyLevel::set_terminal_paint`].
    #[cfg(feature = "terminal")]
    #[inline]
    pub fn mark_terminal_paint(&mut self) {
        self.note_app_work();
        self.level.set_terminal_paint();
    }

    /// Animation and deferred continuous work keep the same frame deadline even when they
    /// require layout or rebuilding a view. Explicit layout/full updates still bypass that gate.
    pub fn merge_continuous_level(&mut self, level: DirtyLevel) {
        if level.is_dirty() {
            self.note_app_work();
        }
        self.level.merge(level);
    }

    /// Merge a level that is presented without waiting for the frame clock.
    pub fn merge_immediate_level(&mut self, level: DirtyLevel) {
        if level.is_dirty() {
            self.note_app_work();
            self.immediate_layout = true;
            self.level.merge(level);
        }
    }

    /// Make the marks `mark` makes on behalf of input aimed at the DevTools panel. They dirty the
    /// frame as usual, but do not count as app work.
    pub fn mark_devtools_input(&mut self, mark: impl FnOnce(&mut Self)) {
        let before = self.begin_devtools_input();
        mark(self);
        self.end_devtools_input(before);
    }

    /// Bring back a frame held over from an earlier pass, keeping whether only input aimed at the
    /// DevTools panel dirtied it.
    pub fn merge_held_frame(&mut self, level: DirtyLevel, continuous: bool, devtools_only: bool) {
        let merge = |dirty: &mut Self| {
            if continuous {
                dirty.merge_continuous_level(level);
            } else {
                dirty.merge_immediate_level(level);
            }
        };
        if devtools_only {
            self.mark_devtools_input(merge);
        } else {
            merge(self);
        }
    }

    /// Start marks that may turn out to be for input aimed at the DevTools panel. Pass the result
    /// to [`Self::end_devtools_input`] once they are known to be.
    pub fn begin_devtools_input(&self) -> bool {
        #[cfg(feature = "devtools")]
        {
            self.app_work
        }
        #[cfg(not(feature = "devtools"))]
        false
    }

    /// The marks made since [`Self::begin_devtools_input`] were for input aimed at the DevTools
    /// panel: they keep the frame dirty but are not app work.
    pub fn end_devtools_input(&mut self, app_work_before: bool) {
        #[cfg(feature = "devtools")]
        {
            self.app_work = app_work_before;
            self.devtools_input |= self.is_dirty();
        }
        #[cfg(not(feature = "devtools"))]
        let _ = app_work_before;
    }

    /// Whether input aimed at the DevTools panel is all that dirtied this frame, in either order.
    pub fn devtools_input_only(&self) -> bool {
        #[cfg(feature = "devtools")]
        {
            self.devtools_input && !self.app_work
        }
        #[cfg(not(feature = "devtools"))]
        false
    }

    pub fn continuous_frame(&self) -> bool {
        self.is_dirty() && !self.immediate_layout
    }

    #[inline]
    pub fn is_dirty(&self) -> bool {
        self.level.is_dirty()
    }

    #[inline]
    pub fn level(&self) -> DirtyLevel {
        self.level
    }
}

/// Active drag operation - only one can be active at a time.
///
/// This enum enforces the invariant that at most one drag operation is active,
/// making invalid states unrepresentable.
#[derive(Clone, Debug, Default)]
pub(crate) enum ActiveDrag {
    /// No drag operation in progress.
    #[default]
    None,
    /// Scrollbar thumb drag.
    Scrollbar(ScrollbarDrag),
    /// Progress bar drag.
    Progress(ProgressDrag),
    /// Controlled column width, tracked by ID while the grid can reorder.
    TableResize {
        id: NodeId,
        column_id: crate::ItemId,
        origin: u16,
        width: u16,
        last: u16,
    },
    /// Slider drag.
    Slider(SliderDrag),
    /// Draggable tab bar drag.
    DraggableTabBar(DraggableTabBarDrag),
    /// Generic drag-and-drop source/target drag.
    DragDrop(DragDropDrag),
    /// Splitter handle drag.
    Splitter(SplitterDrag),
    /// TextArea text selection drag.
    TextArea(TextAreaDrag),
    /// Input text selection drag.
    Input(InputDrag),
    /// HexArea byte selection drag.
    HexArea(HexAreaDrag),
    /// Terminal text selection drag.
    #[cfg(feature = "terminal")]
    Terminal(TerminalDrag),
    /// DocumentView text selection drag.
    DocumentView(DocumentViewDrag),
}

impl ActiveDrag {
    /// Returns true if any drag operation is active.
    pub fn is_active(&self) -> bool {
        !matches!(self, Self::None)
    }

    /// Clear the active drag, returning to None state.
    pub fn clear(&mut self) {
        *self = Self::None;
    }
}

#[derive(Default)]
pub(crate) struct DragState {
    pub keyboard: Option<crate::app::input::handlers::keyboard_drag::KeyboardDrag>,
    clock: Option<crate::core::runtime_env::SessionClock>,
    /// The currently active drag operation.
    pub active: ActiveDrag,
    /// Scrollbar-specific: whether recalculation is needed after resize.
    pub scrollbar_recalc: bool,
    /// Scrollbar-specific: cached rect for detecting resize during drag.
    pub scrollbar_rect: Option<Rect>,
    /// Set during an active drag when edge autoscroll changed a ScrollView
    /// offset and a layout reconcile is required.
    pub autoscroll_layout_dirty: bool,
    /// Last pointer position seen for the active drag.
    pub last_pointer_pos: Option<(u16, u16)>,
    /// Last time stationary drag autoscroll advanced.
    pub last_autoscroll_tick: Option<Instant>,
}

impl DragState {
    pub(crate) fn with_clock(clock: crate::core::runtime_env::SessionClock) -> Self {
        Self {
            clock: Some(clock),
            ..Self::default()
        }
    }

    /// Check if any drag operation is active.
    pub fn is_active(&self) -> bool {
        self.active.is_active()
    }

    /// Clear all drag state.
    pub fn clear(&mut self) {
        self.active.clear();
        self.scrollbar_recalc = false;
        self.scrollbar_rect = None;
        self.autoscroll_layout_dirty = false;
        self.last_pointer_pos = None;
        self.last_autoscroll_tick = None;
    }

    pub fn remember_pointer(&mut self, x: u16, y: u16) {
        self.last_pointer_pos = Some((x, y));
        self.last_autoscroll_tick = Some(
            self.clock
                .as_ref()
                .map_or_else(Instant::now, |clock| clock.now()),
        );
    }
}

#[derive(Default)]
pub(crate) struct WidgetState {
    /// Internal cursor/anchor state for read_only widgets without on_change callback.
    pub read_only_selection: HashMap<NodeId, (usize, Option<usize>)>,
    pub input_history: HashMap<NodeId, TextInput>,
    pub textarea_history: HashMap<NodeId, TextEditor>,
    pub text_area_vim_state: HashMap<NodeId, TextAreaVimState>,
    pub hex_history: HashMap<NodeId, HexHistory>,
    pub hex_pending_edit: HashMap<NodeId, HexPendingEdit>,
}

impl WidgetState {
    /// Drop per-node caches whose node has left the tree or changed kind.
    ///
    /// Every runtime calls this after reconciliation. A cache that keeps a stale [`NodeId`] hands
    /// it back as a candidate later, and reading it trips the arena's validity assertion or, in a
    /// release build, reads whatever now occupies that slot.
    pub(crate) fn prune(&mut self, tree: &NodeTree) {
        self.read_only_selection.retain(|id, _| tree.is_valid(*id));
        self.input_history.retain(|id, _| {
            tree.is_valid(*id) && matches!(tree.node(*id).kind, NodeKind::Input(_))
        });
        self.textarea_history.retain(|id, _| {
            tree.is_valid(*id) && matches!(tree.node(*id).kind, NodeKind::TextArea(_))
        });
        self.text_area_vim_state.retain(|id, _| {
            tree.is_valid(*id)
                && matches!(&tree.node(*id).kind, NodeKind::TextArea(ta) if ta.vim_motions)
        });
        self.hex_history.retain(|id, _| {
            tree.is_valid(*id) && matches!(tree.node(*id).kind, NodeKind::HexArea(_))
        });
        self.hex_pending_edit.retain(|id, _| {
            tree.is_valid(*id) && matches!(tree.node(*id).kind, NodeKind::HexArea(_))
        });
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct HexPendingEdit {
    pub index: usize,
    pub high_nibble: u8,
    pub before_byte: u8,
}

/// Screen the runtime itself knows changed, and nothing else did, so a repaint can be limited to
/// it. See [`DirtyLevel::DamagePaintOnly`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct PaintDamage {
    /// Nodes whose whole rows repaint, including spinners and local editor changes.
    pub nodes: Vec<crate::core::node::NodeId>,
    /// Frame areas that repaint alone: where render-resolved animations that changed are painted.
    pub areas: Vec<crate::style::Rect>,
}

impl PaintDamage {
    pub(crate) fn add_areas(&mut self, areas: impl IntoIterator<Item = crate::style::Rect>) {
        for area in areas {
            if !self.areas.contains(&area) {
                self.areas.push(area);
            }
        }
    }

    pub(crate) fn clear(&mut self) {
        self.nodes.clear();
        self.areas.clear();
    }
}

pub(crate) struct AnimationState {
    pub(crate) clock: crate::core::runtime_env::SessionClock,
    pub last_blink: Instant,
    pub blink_visible: bool,
    pub last_spinner_tick: Instant,
    pub spinner_frame: usize,
    pub spinner_tick_interval: std::time::Duration,
    /// What runtime-owned sources changed since the last completed paint: spinner glyphs and
    /// render-resolved animations. Kept across paced frames, and discarded when a broader paint
    /// supersedes them.
    pub paint_damage: PaintDamage,
    pub last_animated_tick: Instant,
    pub last_effect_tick: Instant,
    #[cfg(feature = "image")]
    pub last_image_tick: Instant,
    #[cfg(feature = "image")]
    pub last_image_protocol_epoch: u64,
    #[cfg(feature = "image")]
    pub image_animation_suspend_until: Option<Instant>,
    #[cfg(feature = "image")]
    pub last_image_layout_hash: Option<u64>,
    /// `Image` widgets that moved to another frame since the last draw.
    #[cfg(feature = "image")]
    pub advanced_images: Vec<crate::core::node::NodeId>,
    /// Animated/popover/portal widgets whose motion ticked since the last draw.
    pub motion_only_nodes: Vec<crate::core::node::NodeId>,
    /// Managed overlays whose opacity/slide transition ticked since the last draw.
    pub motion_only_overlays: Vec<crate::overlay::OverlayId>,
    pub last_overlay_tick: Instant,
    pub effect_phase_tick: u64,
    /// Whether the pending command chord counted as revealed on the previous cycle, so the frame
    /// that crosses `command_chord_reveal_delay` repaints exactly once.
    pub command_chord_revealed: bool,
    /// Whether image rendering was suspended during the previous cycle.
    /// Used to detect the suspension-expired transition and trigger a repaint.
    #[cfg(feature = "image")]
    pub image_rendering_was_suspended: bool,
}

impl AnimationState {
    pub(crate) fn new(clock: crate::core::runtime_env::SessionClock) -> Self {
        let now = clock.now();
        Self {
            clock,
            last_blink: now,
            blink_visible: true,
            last_spinner_tick: now,
            spinner_frame: 0,
            spinner_tick_interval: std::time::Duration::from_millis(50),
            paint_damage: PaintDamage::default(),
            last_animated_tick: now,
            last_effect_tick: now,
            command_chord_revealed: false,
            #[cfg(feature = "image")]
            last_image_tick: now,
            #[cfg(feature = "image")]
            last_image_protocol_epoch: 0,
            #[cfg(feature = "image")]
            image_animation_suspend_until: None,
            #[cfg(feature = "image")]
            last_image_layout_hash: None,
            #[cfg(feature = "image")]
            advanced_images: Vec::new(),
            motion_only_nodes: Vec::new(),
            motion_only_overlays: Vec::new(),
            last_overlay_tick: now,
            effect_phase_tick: 0,
            #[cfg(feature = "image")]
            image_rendering_was_suspended: false,
        }
    }

    /// Reset blink to visible state and restart the blink timer.
    pub fn reset_blink(&mut self) {
        self.blink_visible = true;
        self.last_blink = self.clock.now();
    }
}

impl Default for AnimationState {
    fn default() -> Self {
        Self::new(crate::core::runtime_env::SessionClock::new(
            crate::automation::ClockMode::Realtime,
        ))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HoverPaintTarget {
    DraggableTabBar(crate::widgets::draggable_tab_bar::DraggableTabHitTarget),
    FrameLabel(crate::widgets::internal::FrameLabelTarget),
    TextArea {
        sentinel_byte: Option<usize>,
        diff_separator_source_line: Option<usize>,
    },
    DocumentViewDiffSeparator {
        source_line: usize,
    },
}

#[derive(Default)]
pub(crate) struct MouseTrackingState {
    pub hovered: Option<NodeId>,
    /// MouseRegion ancestors currently containing the hovered node.
    ///
    /// This is a snapshot from the previous hover pass. Keeping the callback
    /// and paint flag lets a later reconcile emit leave and repaint even when
    /// the region moved, became disabled, or changed its hit-test.
    pub mouse_region_hover_chain: Vec<MouseRegionHoverState>,
    /// The list row last reported to `List::on_hover`, with the callback that will hear it leave.
    pub list_row_hover: Option<ListRowHoverState>,
    /// The document hint last reported to its tooltip host, with the callback that will hear it
    /// leave.
    pub document_hint_hover: Option<DocumentHintHoverState>,
    /// For List/Table/Tabs: track which item is hovered to avoid re-renders on same item.
    pub hovered_item_index: Option<usize>,
    /// Richer renderer-level hover target for widgets where an item index is insufficient.
    pub hover_paint_target: Option<HoverPaintTarget>,
    /// List/Table nodes where `item_hover_style` is suppressed until the mouse moves.
    pub suppress_pointer_item_hover_nodes: std::collections::HashSet<NodeId>,
    /// Nodes whose row selection changed from a click this frame (not keyboard/programmatic).
    pub pointer_driven_item_hover_selection: std::collections::HashSet<NodeId>,
    /// The cell where keyboard input dismissed hover. Keep the actual position for
    /// context menus and shortcuts, but don't re-hover that cell on the next layout.
    pub dismissed_hover: Option<(u16, u16)>,
    pub last_mouse: Rc<Cell<Option<(u16, u16)>>>,
    /// Where inside its cell the last pointer position was, when the host reported pixels.
    ///
    /// Nothing in the widget tree is laid out finely enough to care; it exists so a terminal
    /// forwarding to a child that asked for pixel reports can pass on the precision it was given
    /// rather than the cell corner.
    pub sub_cell: Cell<Option<(u16, u16)>>,
    pub text_hit: Option<crate::host::TextHit>,
    /// Whether the most recent host pointer report fell outside the window's content bounds
    /// during an active drag or release.
    pub pointer_outside: Cell<bool>,
    /// For double/triple-click detection.
    pub last_click: Option<ClickState>,
    /// Track the node where the left mouse button was pressed to differentiate dragging from clicking.
    pub left_down_node: Option<NodeId>,
    /// Track the interactive `FrameLabel` target pressed on left-button down so releasing on a
    /// different label or non-label cell of the same frame does not fire a click.
    pub left_down_frame_label: Option<crate::widgets::internal::FrameLabelTarget>,
    /// Track the (x, y) position of the left mouse button press to calculate drag threshold.
    pub left_down_pos: Option<(u16, u16)>,
    /// Whether the mouse has moved far enough from the press position to cancel a logical click.
    pub drag_threshold_exceeded: bool,
    /// Whether the logical click (MouseUp) should be suppressed because a widget handled it during Down.
    pub click_consumed: bool,
    /// A context-menu handler owns the right-button gesture until its release.
    pub context_menu_press_consumed: bool,
    /// A left press consumed by an overlay owns the remainder of the gesture.
    pub overlay_left_press_consumed: bool,
    /// The terminal that received the right-button press, if any.
    #[cfg(feature = "terminal")]
    pub terminal_right_press:
        Option<crate::app::mouse_dispatch::terminal_right::TerminalRightPress>,
    /// A middle-click handler owns drag/release even after its subtree disappears.
    pub middle_click_press_consumed: bool,
    /// The held buttons whose press ran an app shortcut, which owns their drag and release.
    pub bound_presses: Vec<MouseButton>,
    /// A secondary press reached the clipboard paste fallback during this pointer dispatch.
    #[cfg(all(feature = "ui-snapshot-json", not(target_arch = "wasm32")))]
    pub pointer_paste_requested: bool,
    /// A modified terminal-link press waiting for release on the same destination.
    pub terminal_link_press: Option<TerminalLinkPress>,
    /// A left press consumed because it only focused a mouse-tracking terminal.
    ///
    /// Drag and release belong to the same gesture, so they must be consumed too; otherwise the
    /// child receives a release without the press that began it. A fresh press clears stale state
    /// left by a release the host never delivered.
    #[cfg(feature = "terminal")]
    pub terminal_focus_press_consumed: bool,
    /// Terminal currently painting one modifier-hovered link, with its hover callback.
    #[cfg(feature = "terminal")]
    pub terminal_link_hover: Option<TerminalLinkHoverState>,
    /// Modifiers last seen on a pointer report or modifier-key refresh, used to revalidate
    /// terminal link hover under a stationary pointer after layout or content changes.
    #[cfg(feature = "terminal")]
    pub last_pointer_mods: crate::core::event::KeyMods,
    /// Pending drag source candidate captured on left button down.
    pub pending_drag_source: Option<crate::app::input::mouse::DragSourceGrab>,
    /// Pending or active `MouseRegion` drag callback target.
    pub mouse_region_drag: Option<MouseRegionDragState>,
    /// Left-button press captured by a `click_through` `MouseRegion` while waiting to see whether
    /// pointer movement crosses its drag threshold. Replayed below the region on release if no
    /// drag starts.
    pub pending_click_through: Option<crate::core::event::MouseEvent>,
    /// Left-button gesture that passed straight through a `click_through` `MouseRegion` (for
    /// example because its drag modifiers were not held), so drag and release also skip it.
    pub click_through_left_gesture: bool,
    /// Pending or active `PanView` drag-to-pan target.
    pub pan_view_drag: Option<PanViewDragState>,
    /// Diff gutter drag that will emit one inclusive source range on release.
    #[cfg(feature = "diff-view")]
    pub diff_line_range_drag: Option<DiffLineRangeDragState>,
}

#[derive(Clone)]
pub(crate) struct ListRowHoverState {
    pub id: NodeId,
    pub index: usize,
    pub on_hover: Callback<crate::widgets::ListHoverEvent>,
}

#[derive(Clone)]
pub(crate) struct DocumentHintHoverState {
    pub id: NodeId,
    pub hint: crate::widgets::document_view::node::DocumentHoverHint,
    pub on_hover_hint: Callback<Option<crate::widgets::document_view::node::DocumentHoverHint>>,
}

#[derive(Clone)]
pub(crate) struct MouseRegionHoverState {
    pub id: NodeId,
    /// The region's `hover_identity`: the same node under another identity is another region.
    pub identity: u64,
    pub on_hover_change: Option<Callback<bool>>,
    pub(crate) on_hover_press: Option<Callback<()>>,
    pub affects_paint: bool,
}

#[cfg(feature = "terminal")]
#[derive(Clone)]
pub(crate) struct TerminalLinkHoverState {
    pub node_id: NodeId,
    pub hover: crate::widgets::internal::TerminalLinkHover,
    pub on_link_hover: Option<Callback<Option<crate::widgets::TerminalLinkEvent>>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TerminalLinkPress {
    pub node_id: NodeId,
    pub uri: std::sync::Arc<str>,
    #[cfg(feature = "terminal")]
    pub kind: crate::widgets::TerminalLinkKind,
}

impl MouseTrackingState {
    /// Repeated motion reports and layout passes at the dismissed cell keep hover off.
    pub(crate) fn accept_hover_at(&mut self, x: u16, y: u16) -> bool {
        if self.dismissed_hover == Some((x, y)) {
            return false;
        }
        self.dismissed_hover = None;
        true
    }

    pub(crate) fn hover_position(&self) -> Option<(u16, u16)> {
        self.last_mouse
            .get()
            .filter(|pos| Some(*pos) != self.dismissed_hover)
    }

    /// Consume drag/release even if the handler was removed or the pointer left it.
    /// A fresh right press abandons stale state from a lost release.
    pub(crate) fn consume_context_menu_gesture(&mut self, kind: MouseKind) -> bool {
        match kind {
            MouseKind::Down(MouseButton::Right) => {
                self.context_menu_press_consumed = false;
                false
            }
            MouseKind::Drag(MouseButton::Right) => self.context_menu_press_consumed,
            MouseKind::Up(MouseButton::Right) => {
                std::mem::take(&mut self.context_menu_press_consumed)
            }
            _ => false,
        }
    }

    pub(crate) fn consume_overlay_left_gesture(&mut self, kind: MouseKind) -> bool {
        match kind {
            MouseKind::Down(MouseButton::Left) => {
                self.overlay_left_press_consumed = false;
                false
            }
            MouseKind::Drag(MouseButton::Left) => self.overlay_left_press_consumed,
            MouseKind::Up(MouseButton::Left) => {
                std::mem::take(&mut self.overlay_left_press_consumed)
            }
            _ => false,
        }
    }

    /// A new press recovers ownership after a lost middle-button release.
    pub(crate) fn consume_middle_click_gesture(&mut self, kind: MouseKind) -> bool {
        match kind {
            MouseKind::Down(MouseButton::Middle) => {
                self.middle_click_press_consumed = false;
                false
            }
            MouseKind::Drag(MouseButton::Middle) => self.middle_click_press_consumed,
            MouseKind::Up(MouseButton::Middle) => {
                std::mem::take(&mut self.middle_click_press_consumed)
            }
            _ => false,
        }
    }

    /// Share the runtime's last-pointer cell so `Context::last_mouse` sees the same value.
    pub(crate) fn with_pointer_cell(last_mouse: Rc<Cell<Option<(u16, u16)>>>) -> Self {
        Self {
            last_mouse,
            ..Self::default()
        }
    }
}

#[derive(Clone)]
pub(crate) struct MouseRegionDragState {
    pub node_id: NodeId,
    pub button: MouseButton,
    pub origin: (u16, u16),
    pub origin_local: (u16, u16),
    pub origin_sub_cell: Option<(u16, u16)>,
    pub last_pos: (u16, u16),
    pub last_sub_cell: Option<(u16, u16)>,
    pub started: bool,
    /// The region as last seen in the tree. A started gesture belongs to the pointer, not to the
    /// node it began on, so this keeps delivering it if a re-render removes that node.
    pub target: MouseRegionDragTarget,
}

/// What a mouse-region drag needs from its region, for the button that started it.
#[derive(Clone)]
pub(crate) struct MouseRegionDragTarget {
    pub rect: crate::Rect,
    pub pointer: Option<crate::style::PointerShape>,
    pub on_drag_start: Option<crate::callback::Callback<crate::core::event::MouseDragEvent>>,
    pub on_drag: Option<crate::callback::Callback<crate::core::event::MouseDragEvent>>,
    pub on_drag_end: Option<crate::callback::Callback<crate::core::event::MouseDragEvent>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PanViewDragState {
    pub node_id: NodeId,
    pub last_pos: (u16, u16),
    pub started: bool,
}

#[cfg(feature = "diff-view")]
pub(crate) struct DiffLineRangeDragState {
    pub node_id: NodeId,
    pub callback: Callback<crate::widgets::DiffLineRangeEvent>,
    pub start: crate::widgets::DiffLineClickEvent,
}

/// A keyed terminal node can be rebound to another live child without moving focus.
#[cfg(feature = "terminal")]
#[derive(Clone)]
pub(crate) struct TerminalFocusRecipient {
    pub node_id: NodeId,
    pub screen: Option<crate::widgets::TerminalScreenHandle>,
    // Reconciliation can remove the focused node or its input handler before focus-out.
    pub on_input: Callback<crate::widgets::TerminalInputEvent>,
}

#[cfg(feature = "terminal")]
impl PartialEq for TerminalFocusRecipient {
    fn eq(&self, other: &Self) -> bool {
        // view() can recreate the input callback without changing the focused child.
        self.node_id == other.node_id && self.screen == other.screen
    }
}

pub(crate) struct FocusState {
    pub policy: FocusPolicy,
    pub focused: Option<NodeId>,
    pub focused_key: Option<Key>,
    pub focused_tag: Option<Tag>,
    pub focus_stack: Vec<FocusStackEntry>,
    pub unclassified_focus_request: Option<Key>,
    pub deferred_outside_focus: Option<Key>,
    pub last_notified: Option<NotifiedFocus>,
    pub window_focused: bool,
    #[cfg(feature = "terminal")]
    pub last_emitted_terminal_focus: Option<TerminalFocusRecipient>,
}

impl FocusState {
    /// Borrow this state for the shared focus service.
    ///
    /// Takes `&mut self` rather than `&mut` the whole host so callers can still
    /// hold `&NodeTree` from a sibling field.
    pub(crate) fn refs(&mut self) -> crate::app::focus_service::FocusRefs<'_> {
        crate::app::focus_service::FocusRefs {
            policy: self.policy,
            focused: &mut self.focused,
            focused_key: &mut self.focused_key,
            focused_tag: &mut self.focused_tag,
            focus_stack: &mut self.focus_stack,
            unclassified_focus_request: &mut self.unclassified_focus_request,
            deferred_outside_focus: &mut self.deferred_outside_focus,
        }
    }
}

impl Default for FocusState {
    fn default() -> Self {
        Self {
            policy: FocusPolicy::default(),
            focused: None,
            focused_key: None,
            focused_tag: None,
            focus_stack: Vec::new(),
            unclassified_focus_request: None,
            deferred_outside_focus: None,
            last_notified: None,
            window_focused: true,
            #[cfg(feature = "terminal")]
            last_emitted_terminal_focus: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ViewportMetrics {
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_LEVELS: &[DirtyLevel] = &[
        DirtyLevel::None,
        #[cfg(feature = "terminal")]
        DirtyLevel::TerminalGraphicsOnly,
        #[cfg(feature = "terminal")]
        DirtyLevel::TerminalPaintOnly,
        #[cfg(feature = "image")]
        DirtyLevel::ImageFramesOnly,
        DirtyLevel::SurfaceMotionOnly,
        DirtyLevel::DamagePaintOnly,
        DirtyLevel::PaintOnly,
        DirtyLevel::LayoutOnly,
        DirtyLevel::Full,
    ];

    /// Helper: apply merge non-mutably and return the result.
    fn merged(a: DirtyLevel, b: DirtyLevel) -> DirtyLevel {
        let mut out = a;
        out.merge(b);
        out
    }

    #[test]
    fn dirty_level_merge_identity_with_none() {
        for &level in ALL_LEVELS {
            assert_eq!(merged(level, DirtyLevel::None), level);
        }
    }

    /// New image frames alone skip painting; with anything else, they are painted with it.
    #[cfg(feature = "image")]
    #[test]
    fn image_frames_lose_their_proof_to_any_other_change() {
        let frames = DirtyLevel::ImageFramesOnly;
        assert_eq!(merged(frames, frames), frames);
        for &other in ALL_LEVELS {
            if matches!(other, DirtyLevel::None | DirtyLevel::ImageFramesOnly) {
                continue;
            }
            let painted = merged(other, DirtyLevel::PaintOnly);
            assert_eq!(merged(frames, other), painted, "{other:?}");
        }
    }

    /// Pure surface-motion updates alone skip painting; with anything else, they are painted with it.
    #[test]
    fn surface_motion_loses_its_proof_to_any_other_change() {
        let motion = DirtyLevel::SurfaceMotionOnly;
        assert_eq!(merged(motion, motion), motion);
        for &other in ALL_LEVELS {
            if matches!(other, DirtyLevel::None | DirtyLevel::SurfaceMotionOnly) {
                continue;
            }
            let painted = merged(other, DirtyLevel::PaintOnly);
            assert_eq!(merged(motion, other), painted, "{other:?}");
        }
    }

    #[test]
    fn damage_paint_loses_its_proof_to_any_broader_paint_in_either_order() {
        for broader in [
            DirtyLevel::PaintOnly,
            DirtyLevel::LayoutOnly,
            DirtyLevel::Full,
        ] {
            assert_eq!(merged(DirtyLevel::DamagePaintOnly, broader), broader);
            assert_eq!(merged(broader, DirtyLevel::DamagePaintOnly), broader);
        }
        #[cfg(feature = "terminal")]
        for narrower in [
            DirtyLevel::TerminalPaintOnly,
            DirtyLevel::TerminalGraphicsOnly,
        ] {
            assert_eq!(
                merged(DirtyLevel::DamagePaintOnly, narrower),
                DirtyLevel::DamagePaintOnly
            );
            assert_eq!(
                merged(narrower, DirtyLevel::DamagePaintOnly),
                DirtyLevel::DamagePaintOnly
            );
        }
    }

    #[test]
    fn dirty_level_merge_commutativity() {
        for &a in ALL_LEVELS {
            for &b in ALL_LEVELS {
                assert_eq!(
                    merged(a, b),
                    merged(b, a),
                    "merge is not commutative for ({a:?}, {b:?})",
                );
            }
        }
    }

    #[test]
    fn dirty_level_merge_monotonicity() {
        /// Map each level to a numeric rank for comparison.
        fn rank(l: DirtyLevel) -> u8 {
            match l {
                DirtyLevel::None => 0,
                // Strictly narrower than a generic paint: it promises more, so it must lose to
                // one whichever order they merge in.
                #[cfg(feature = "terminal")]
                DirtyLevel::TerminalGraphicsOnly => 1,
                #[cfg(feature = "terminal")]
                DirtyLevel::TerminalPaintOnly => 2,
                // Promises the least: only image frames moved.
                #[cfg(feature = "image")]
                DirtyLevel::ImageFramesOnly => 1,
                DirtyLevel::SurfaceMotionOnly => 1,
                DirtyLevel::DamagePaintOnly => 3,
                DirtyLevel::PaintOnly => 4,
                DirtyLevel::LayoutOnly => 5,
                DirtyLevel::Full => 6,
            }
        }

        for &a in ALL_LEVELS {
            for &b in ALL_LEVELS {
                let result = merged(a, b);
                assert!(
                    rank(result) >= rank(a) && rank(result) >= rank(b),
                    "merge({a:?}, {b:?}) = {result:?} violates monotonicity",
                );
            }
        }
    }

    #[test]
    fn dirty_level_merge_full_absorbs_everything() {
        for &level in ALL_LEVELS {
            assert_eq!(merged(level, DirtyLevel::Full), DirtyLevel::Full);
            assert_eq!(merged(DirtyLevel::Full, level), DirtyLevel::Full);
        }
    }

    #[test]
    fn dirty_level_merge_cross_level_paint_and_layout() {
        // PaintOnly and LayoutOnly are both below Full but on different
        // "axes" - the lattice join should be LayoutOnly since LayoutOnly
        // implies a repaint anyway (LayoutOnly > PaintOnly in the ordering).
        assert_eq!(
            merged(DirtyLevel::PaintOnly, DirtyLevel::LayoutOnly),
            DirtyLevel::LayoutOnly,
        );
        assert_eq!(
            merged(DirtyLevel::LayoutOnly, DirtyLevel::PaintOnly),
            DirtyLevel::LayoutOnly,
        );
    }

    #[test]
    fn dirty_level_convenience_setters_and_is_dirty() {
        // Default is None, which is not dirty.
        let mut level = DirtyLevel::default();
        assert_eq!(level, DirtyLevel::None);
        assert!(!level.is_dirty());

        // set_paint escalates None → PaintOnly.
        level.set_paint();
        assert_eq!(level, DirtyLevel::PaintOnly);
        assert!(level.is_dirty());

        // set_layout escalates PaintOnly → LayoutOnly.
        level.set_layout();
        assert_eq!(level, DirtyLevel::LayoutOnly);

        // set_full always goes to Full.
        level.set_full();
        assert_eq!(level, DirtyLevel::Full);
    }

    #[test]
    fn dirty_tracker_accumulates_marks() {
        let mut tracker = DirtyTracker::default();
        assert!(!tracker.is_dirty());
        assert_eq!(tracker.level(), DirtyLevel::None);

        tracker.mark_paint();
        assert!(tracker.is_dirty());
        assert_eq!(tracker.level(), DirtyLevel::PaintOnly);

        // Marking layout should escalate.
        tracker.mark_layout();
        assert_eq!(tracker.level(), DirtyLevel::LayoutOnly);

        // Marking paint again should not downgrade.
        tracker.mark_paint();
        assert_eq!(tracker.level(), DirtyLevel::LayoutOnly);

        // Marking full should go to Full.
        tracker.mark_full();
        assert_eq!(tracker.level(), DirtyLevel::Full);
    }

    #[test]
    fn drag_state_default_inactive_and_clear_resets() {
        let mut state = DragState::default();
        assert!(!state.is_active());

        // Simulate some scrollbar-related bookkeeping without constructing
        // a full drag variant - just verify clear() resets auxiliary fields.
        state.scrollbar_recalc = true;
        state.scrollbar_rect = Some(Rect {
            x: 0,
            y: 0,
            w: 10,
            h: 10,
        });
        state.autoscroll_layout_dirty = true;
        state.last_pointer_pos = Some((3, 4));
        state.last_autoscroll_tick = Some(Instant::now());

        state.clear();
        assert!(!state.is_active());
        assert!(!state.scrollbar_recalc);
        assert!(state.scrollbar_rect.is_none());
        assert!(!state.autoscroll_layout_dirty);
        assert!(state.last_pointer_pos.is_none());
        assert!(state.last_autoscroll_tick.is_none());
    }
}

#[cfg(all(test, feature = "terminal"))]
mod terminal_paint_tests {
    use super::{DirtyLevel, DirtyTracker};

    /// A frame stays terminal-only while every source agrees it is.
    #[test]
    fn terminal_paints_compose_with_each_other() {
        let mut dirty = DirtyTracker::default();
        dirty.mark_terminal_paint();
        dirty.mark_terminal_paint();
        assert_eq!(dirty.level(), DirtyLevel::TerminalPaintOnly);
    }

    /// The point of the level: anything that promises nothing widens the frame, whichever order
    /// the two arrive in. Eligibility has to be proven by the whole frame, not by one message.
    #[test]
    fn a_generic_paint_in_the_same_frame_widens_it() {
        let mut terminal_first = DirtyTracker::default();
        terminal_first.mark_terminal_paint();
        terminal_first.mark_paint();
        assert_eq!(terminal_first.level(), DirtyLevel::PaintOnly);

        let mut paint_first = DirtyTracker::default();
        paint_first.mark_paint();
        paint_first.mark_terminal_paint();
        assert_eq!(paint_first.level(), DirtyLevel::PaintOnly);
    }

    /// Layout and full are broader still, and swallow it from either direction.
    #[test]
    fn broader_levels_swallow_a_terminal_paint() {
        for (label, mut dirty) in [
            ("layout after", {
                let mut dirty = DirtyTracker::default();
                dirty.mark_terminal_paint();
                dirty.mark_layout();
                dirty
            }),
            ("layout before", {
                let mut dirty = DirtyTracker::default();
                dirty.mark_layout();
                dirty.mark_terminal_paint();
                dirty
            }),
        ] {
            assert_eq!(dirty.level(), DirtyLevel::LayoutOnly, "{label}");
            dirty.mark_full();
            assert_eq!(dirty.level(), DirtyLevel::Full, "{label}");
        }
    }

    /// It is dirty, so a frame actually happens.
    #[test]
    fn a_terminal_paint_is_dirty() {
        let mut dirty = DirtyTracker::default();
        dirty.mark_terminal_paint();
        assert!(dirty.is_dirty());
    }
}

#[cfg(test)]
mod continuous_frame_tests {
    use super::*;

    #[test]
    fn animation_layout_and_full_updates_share_the_continuous_clock() {
        for level in [
            DirtyLevel::PaintOnly,
            DirtyLevel::LayoutOnly,
            DirtyLevel::Full,
        ] {
            let mut dirty = DirtyTracker::default();
            dirty.merge_continuous_level(level);
            assert!(dirty.continuous_frame());
            dirty.mark_paint();
            assert!(dirty.continuous_frame());
            dirty.mark_layout();
            assert!(!dirty.continuous_frame());
            dirty.merge_continuous_level(DirtyLevel::Full);
            assert!(
                !dirty.continuous_frame(),
                "a deferred animation cannot delay explicit layout"
            );
        }
    }

    #[test]
    fn explicit_full_updates_remain_immediate_in_either_merge_order() {
        let mut dirty = DirtyTracker::default();
        dirty.mark_full();
        dirty.merge_continuous_level(DirtyLevel::Full);
        assert!(!dirty.continuous_frame());
        let mut dirty = DirtyTracker::default();
        dirty.merge_continuous_level(DirtyLevel::Full);
        dirty.mark_full();
        assert!(!dirty.continuous_frame());
    }
}
