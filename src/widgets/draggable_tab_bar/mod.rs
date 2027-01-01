//! Draggable tab bar widget.

mod layout;
mod node;
pub(crate) use node::DraggableTabBarDispatch;
pub(crate) use node::TabLabelClocks;
#[cfg(test)]
pub(crate) use node::draggable_tab_bar_dispatch;

use super::{LabelPresentation, Marquee, MarqueeTrigger};
mod reconcile;

pub use layout::measure_draggable_tab_bar;
pub use node::DraggableTabBarNode;

use super::item_ids::ItemIds;
use super::tabs::{TabIdEvent, TabSelection, with_identity};
use crate::ItemId;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use crate::callback::{Callback, KeyHandler};
use crate::core::element::{Element, ElementKind};
use crate::core::event::MouseEvent;
use crate::style::{BorderStyle, Color, FileIconPalette, Length, Padding, Span, Style, StyleSlot};
use crate::utils::file_icons::FileIconOverride;
use crate::utils::file_icons::file_icon;
use crate::widgets::file_tree::FileIconStyle;
use crate::widgets::{Spinner, TabsEvent, Text};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// Visual variant for [`DraggableTabBar`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum DraggableTabBarVariant {
    /// Classic segmented tabs with optional border.
    #[default]
    Bordered,
    /// One-line frame-like tabs with left accent markers.
    FrameLine,
}

/// Reorder behavior while dragging tabs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum DragReorderMode {
    /// Emit reorder events as soon as drag crosses a tab boundary.
    #[default]
    Live,
    /// Emit a single reorder event when mouse is released.
    OnDrop,
}

/// Overflow behavior for a [`DraggableTabBar`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum DraggableTabBarOverflow {
    /// Keep natural tab widths and enable horizontal scrolling when tabs overflow.
    #[default]
    Scroll,
    /// Shrink tab labels down to `min_tab_width` cells before enabling scrolling.
    ShrinkThenScroll {
        /// Minimum total tab width in terminal cells.
        min_tab_width: u16,
    },
}

/// Behavior kind for a [`DraggableTab`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum DraggableTabKind {
    /// A regular selectable tab.
    ///
    /// Selectable tabs reorder by default. [`DraggableTab::reorderable`]`(false)`
    /// keeps the tab selectable and anchors it so other tabs cannot cross it.
    #[default]
    Tab,
    /// A pinned action item inside the tab strip, such as a `+` new-tab button.
    Action,
}

/// Reorder request with the source item's stable identity.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct DraggableTabReorderIdEvent {
    /// Moved item.
    pub id: ItemId,
    /// Positions and vacant-slot ordering helper.
    pub reorder: DraggableTabReorderEvent,
}

/// Transfer request with identity from the source strip.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct DraggableTabTransferIdEvent {
    /// Moved item.
    pub id: ItemId,
    /// Source and destination bars and positions.
    pub transfer: DraggableTabTransferEvent,
}

/// Event emitted when an action tab is activated.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct DraggableTabActionEvent {
    /// Action tab index in the rendered tab list.
    pub index: usize,
}

/// Event emitted when a close is requested by pointer or keyboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct DraggableTabCloseEvent {
    /// Closed tab index.
    pub index: usize,
}

/// Event emitted when a tab is reordered.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct DraggableTabReorderEvent {
    /// Source tab index in the current order.
    pub from: usize,
    /// Destination tab index in the current order.
    pub to: usize,
}

impl DraggableTabReorderEvent {
    /// A reorder of the tab at `from` to `to`, for moves that do not come from a drag, such as a
    /// menu action.
    pub const fn new(from: usize, to: usize) -> Self {
        Self { from, to }
    }

    /// The order this reorder leaves `len` tabs in, as the index each tab had before it.
    ///
    /// `vacant` says which tabs are [vacant](DraggableTab::vacant). Pass the same answer the tabs
    /// were built with, and the order is the one an [`DragReorderMode::OnDrop`] drag previewed. An
    /// event that does not fit `len` leaves the order unchanged.
    pub fn order(&self, len: usize, vacant: impl Fn(usize) -> bool) -> Vec<usize> {
        let Self { from, to } = *self;
        let mut order: Vec<usize> = (0..len).collect();
        if from >= len || to >= len {
            return order;
        }
        // The slot that absorbs the move: the vacant tab nearest `to`, looking back toward `from`,
        // or `from` itself, which the move empties.
        let gap = if from < to {
            (from + 1..=to).rev().find(|&index| vacant(index))
        } else {
            (to..from).find(|&index| vacant(index))
        }
        .unwrap_or(from);
        order.swap(from, gap);
        let moved = order.remove(gap);
        order.insert(to, moved);
        order
    }
}

/// Event emitted when a tab is transferred to another connected bar.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct DraggableTabTransferEvent {
    /// Source bar identifier.
    pub from_bar: Arc<str>,
    /// Destination bar identifier.
    pub to_bar: Arc<str>,
    /// Source index in `from_bar` before transfer.
    pub from: usize,
    /// Destination index in `to_bar` after transfer.
    pub to: usize,
}

/// Event emitted when a tab drag crosses its threshold and begins.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct DraggableTabDragStartEvent {
    /// Source bar identifier, if set via [`DraggableTabBar::bar_id`].
    pub bar_id: Option<Arc<str>>,
    /// Index of the dragged tab in the source bar.
    pub index: usize,
}

/// Event emitted when an active tab drag ends (on drop or cancel).
///
/// The callback belongs to the bar that started the drag, including after a live
/// transfer. `bar_id` and `index` report where the tab is at the end. `index`
/// changes only when `on_reorder` or `on_transfer` runs.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct DraggableTabDragEndEvent {
    /// Bar that holds the dragged tab when the drag ends.
    pub bar_id: Option<Arc<str>>,
    /// Index of the dragged tab when the drag ends.
    pub index: usize,
    /// Whether the drag was cancelled instead of released normally.
    ///
    /// Escape, a host drag handoff, or a release after the holding bar or tab
    /// disappeared all set this.
    pub cancelled: bool,
}

/// Event emitted while a tab drag has the pointer outside the window.
///
/// Comes on every move out there, from the bar that started the drag. An app that carries the tab
/// to another window starts a drag of its own with the host here; the host taking the pointer
/// cancels the tab drag.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct DraggableTabDragOutsideEvent {
    /// Bar that holds the dragged tab.
    pub bar_id: Option<Arc<str>>,
    /// Index of the dragged tab.
    pub index: usize,
}

/// Typed drag payload delivered to compatible [`DropTarget`](crate::widgets::DropTarget) widgets
/// while dragging a tab from a [`DraggableTabBar`].
///
/// `bar_id` and `index` reflect the tab's committed location. `index` advances when a reorder
/// or transfer callback runs, not when the pointer merely crosses another tab.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct DraggableTabDragPayload {
    /// Current bar identifier holding the dragged tab, if set via [`DraggableTabBar::bar_id`].
    pub bar_id: Option<Arc<str>>,
    /// Current index of the dragged tab in `bar_id`.
    pub index: usize,
}

/// Which part of a tab was hit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DraggableTabHitPart {
    /// Main tab body.
    Body,
    /// Close affordance (`x`) area.
    Close,
}

/// Hit-test result for a tab bar column.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DraggableTabHit {
    /// Tab index.
    pub index: usize,
    /// Hit part.
    pub part: DraggableTabHitPart,
}

/// Inline content rendered before the tab label.
#[derive(Clone, Debug)]
pub(crate) enum TabLeadingContent {
    Spinner(TabLeadingSpinner),
    Text(Text),
}

#[derive(Clone, Debug)]
pub(crate) struct TabLeadingSpinner {
    pub spinner: Spinner<crate::SpinnerFrames>,
    pub auto_frame: bool,
}

impl TabLeadingContent {
    pub(crate) fn from_element(element: Element) -> Self {
        match element.kind {
            ElementKind::Spinner(spinner) => Self::Spinner(TabLeadingSpinner {
                auto_frame: spinner.frame.is_none(),
                spinner,
            }),
            ElementKind::Text(text) => Self::Text(text),
            _ => panic!("DraggableTab::leading only supports Spinner or Text elements"),
        }
    }

    pub(crate) fn spinner_mut(&mut self) -> Option<&mut TabLeadingSpinner> {
        match self {
            Self::Spinner(spinner) => Some(spinner),
            Self::Text(_) => None,
        }
    }

    pub(crate) fn spinner_frame(&self) -> Option<usize> {
        match self {
            Self::Spinner(spinner) => spinner.spinner.frame.filter(|_| spinner.auto_frame),
            Self::Text(_) => None,
        }
    }

    pub(crate) fn has_animated_spinner(&self) -> bool {
        matches!(self, Self::Spinner(slot) if slot.auto_frame && slot.spinner.spinner_style.animated())
    }

    pub(crate) fn to_span(&self) -> Span {
        match self {
            Self::Spinner(spinner) => {
                let frame_str = spinner.spinner.current_frame();
                let pad = spinner.spinner.spinner_style.inline_padding(frame_str);
                let mut span = if pad == 0 {
                    Span::new(frame_str)
                } else {
                    Span::new(format!("{frame_str}{}", " ".repeat(pad)))
                };
                span.style = spinner.spinner.style;
                span
            }
            Self::Text(text) => {
                let mut span = Span::new(text.plain_content());
                let span_style = text
                    .spans
                    .first()
                    .map(|span| span.style)
                    .unwrap_or_default();
                span.style = text.style.patch(span_style);
                span
            }
        }
    }
}

/// A single draggable tab item.
#[derive(Clone, Debug)]
pub struct DraggableTab {
    pub(crate) id: Option<ItemId>,
    pub(crate) disabled: bool,
    pub(crate) label: Arc<str>,
    pub(crate) semantic_description: Option<Arc<str>>,
    pub(crate) kind: DraggableTabKind,
    pub(crate) style: Style,
    pub(crate) hover_style: Style,
    pub(crate) active_style: Style,
    pub(crate) accent_style: Style,
    pub(crate) active_accent_style: Style,
    pub(crate) closeable: bool,
    pub(crate) reorderable: bool,
    pub(crate) vacant: bool,
    pub(crate) icon: Option<Span>,
    pub(crate) leading: Option<TabLeadingContent>,
    pub(crate) path: Option<Arc<str>>,
    pub(crate) right_badge: Option<Span>,
    pub(crate) capped: bool,
    pub(crate) effects: Vec<crate::style::VisualEffect>,
    /// The label the app gave this tab, kept when [`DraggableTabBar::position_label`] replaced
    /// `label` with its formatted text, so a previewed position can be formatted again.
    pub(crate) base_label: Option<Arc<str>>,
}

impl DraggableTab {
    /// Create a tab with label.
    pub fn new(label: impl Into<Arc<str>>) -> Self {
        Self {
            id: None,
            disabled: false,
            label: label.into(),
            semantic_description: None,
            kind: DraggableTabKind::Tab,
            style: Style::default(),
            hover_style: Style::default(),
            active_style: Style::default(),
            accent_style: Style::default(),
            active_accent_style: Style::default(),
            closeable: false,
            reorderable: true,
            vacant: false,
            icon: None,
            leading: None,
            path: None,
            right_badge: None,
            capped: false,
            effects: Vec::new(),
            base_label: None,
        }
    }

    /// Identify this item across insertion, removal and reorder within its strip.
    pub fn id(mut self, id: impl Into<ItemId>) -> Self {
        self.id = Some(id.into());
        self
    }

    /// Keep the item visible but prevent new interactions.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Describe a status the tab's label does not convey, for assistive technology.
    pub fn semantic_description(mut self, description: impl Into<Arc<str>>) -> Self {
        self.semantic_description = Some(description.into());
        self
    }

    /// Create a pinned action tab, such as a `+` new-tab button.
    ///
    /// Action tabs emit [`DraggableTabBar::on_action`] instead of changing the
    /// active tab, and do not participate in drag reordering.
    pub fn action(label: impl Into<Arc<str>>) -> Self {
        Self::new(label).kind(DraggableTabKind::Action)
    }

    /// Set tab behavior kind.
    pub fn kind(mut self, kind: DraggableTabKind) -> Self {
        self.kind = kind;
        self
    }

    /// Set tab style.
    pub fn style(mut self, style: Style) -> Self {
        self.style = style;
        self
    }

    /// Set this tab's hover style.
    ///
    /// This patches over [`DraggableTabBar::tab_hover_style`] for inactive tabs.
    /// Active tabs keep active styling and do not receive hover styling.
    pub fn hover_style(mut self, style: Style) -> Self {
        self.hover_style = style;
        self
    }

    /// Set this tab's active style.
    ///
    /// This patches over [`DraggableTabBar::active_style`] when this tab is selected.
    pub fn active_style(mut self, style: Style) -> Self {
        self.active_style = style;
        self
    }

    /// Set this tab's accent style for the `FrameLine` variant.
    ///
    /// This patches over [`DraggableTabBar::accent_style`] for this tab's accent marker.
    pub fn accent_style(mut self, style: Style) -> Self {
        self.accent_style = style;
        self
    }

    /// Set this tab's active accent style for the `FrameLine` variant.
    ///
    /// This patches over [`DraggableTabBar::active_accent_style`] when this tab is selected.
    pub fn active_accent_style(mut self, style: Style) -> Self {
        self.active_accent_style = style;
        self
    }

    /// Enable or disable close affordance for this tab.
    pub fn closeable(mut self, closeable: bool) -> Self {
        self.closeable = closeable;
        self
    }

    /// Whether this selectable tab can be reordered or transferred.
    ///
    /// `false` keeps the tab selectable, hoverable, and closeable, and turns it
    /// into a reorder barrier: it cannot start a drag, and other tabs cannot
    /// move across it. Action tabs stay non-reorderable either way.
    ///
    /// Defaults to `true`.
    pub fn reorderable(mut self, reorderable: bool) -> Self {
        self.reorderable = reorderable;
        self
    }

    /// Whether this tab is an empty slot that gives way to a reorder.
    ///
    /// Use it where tabs stand for numbered slots and some hold nothing. A
    /// [`DragReorderMode::OnDrop`] preview moves the other tabs only as far as the vacant tab
    /// nearest the drop, looking back toward the dragged tab, and that vacant tab takes the slot
    /// the drag left. Dropping onto a vacant tab moves nothing else. With no vacant tab in the
    /// way, every tab between moves one slot.
    ///
    /// Apply the drop with [`DraggableTabReorderEvent::order`], which follows the same rule. `Live`
    /// drags cross one tab at a time and ignore this.
    ///
    /// Defaults to `false`.
    pub fn vacant(mut self, vacant: bool) -> Self {
        self.vacant = vacant;
        self
    }

    /// Set a custom icon rendered before the label.
    pub fn icon(mut self, icon: impl Into<Span>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    /// Set inline content rendered before the label (replaces icon when set).
    ///
    /// Supports [`Spinner`] and [`Text`] elements. Spinner label/layout
    /// properties and text layout properties are ignored because the tab owns
    /// its own label and sizing.
    pub fn leading(mut self, leading: Element) -> Self {
        self.leading = Some(TabLeadingContent::from_element(leading));
        self
    }

    /// Set file path used for automatic file-icon resolution.
    pub fn path(mut self, path: impl Into<Arc<str>>) -> Self {
        self.path = Some(path.into());
        self
    }

    /// Set a generic right-side badge rendered after the label.
    pub fn right_badge(mut self, badge: impl Into<Span>) -> Self {
        self.right_badge = Some(badge.into());
        self
    }

    /// Draw this tab's end caps even when it is neither active nor hovered.
    ///
    /// [`DraggableTabBar::caps`] normally shapes only the active and hovered tabs, because those
    /// are the two the widget knows are emphasized. A tab carrying its own background for an
    /// app-specific reason, such as an unsaved marker or an error state, is emphasized too, and
    /// without this reads as a flat colored block beside shaped peers.
    ///
    /// The remaining cap conditions still apply: its background must differ from the strip's, and
    /// the caps must fit the padding cells they replace.
    pub fn capped(mut self, capped: bool) -> Self {
        self.capped = capped;
        self
    }

    /// Append a render-time visual post-processing effect to this tab.
    ///
    /// Effects run over this tab's painted cell rect (clipped to the visible tab strip), so
    /// spatial and animated effects like [`VisualEffect::Shimmer`](crate::style::VisualEffect::Shimmer)
    /// track the tab's own width even while overflowing or drag-reordering.
    pub fn effect(mut self, effect: crate::style::VisualEffect) -> Self {
        self.effects.push(effect);
        self
    }

    /// Append a user-defined per-cell visual effect to this tab.
    ///
    /// Tabs pass the painted cell as the backdrop for effects that request it. Use an
    /// [`EffectScope`](crate::widgets::EffectScope) around the bar to capture a
    /// pre-paint backdrop.
    pub fn custom_effect(self, effect: impl crate::style::CellEffect) -> Self {
        self.effect(crate::style::VisualEffect::Custom(Arc::new(effect)))
    }

    /// Append visual effects to this tab from an iterator.
    pub fn effects<I>(mut self, effects: I) -> Self
    where
        I: IntoIterator<Item = crate::style::VisualEffect>,
    {
        self.effects.extend(effects);
        self
    }
}

impl From<&'static str> for DraggableTab {
    fn from(value: &'static str) -> Self {
        Self::new(value)
    }
}

impl From<String> for DraggableTab {
    fn from(value: String) -> Self {
        Self::new(value)
    }
}

impl From<Arc<str>> for DraggableTab {
    fn from(value: Arc<str>) -> Self {
        Self::new(value)
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct TabMetrics {
    pub width: usize,
    pub close_start: Option<usize>,
    pub close_end: Option<usize>,
    pub label_width: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum OverflowControlSide {
    Left,
    Right,
}

#[derive(Clone, Debug)]
pub(crate) struct OverflowControl {
    pub start: usize,
    pub end: usize,
    pub label: Arc<str>,
}

/// Builds the label rendered on an overflow control from the hidden tab count.
pub(crate) type OverflowLabelFormatter = Arc<dyn Fn(usize) -> Arc<str>>;

/// Builds the label a tab draws from its position in the strip and its own label.
pub(crate) type PositionLabelFormatter = Arc<dyn Fn(usize, &str) -> Arc<str>>;

/// Label formatters for the left/right overflow controls.
///
/// `None` on a side keeps the default Nerd Font label for that side.
#[derive(Clone, Default)]
pub(crate) struct OverflowLabels {
    pub left: Option<OverflowLabelFormatter>,
    pub right: Option<OverflowLabelFormatter>,
}

impl OverflowLabels {
    pub(crate) fn label(&self, side: OverflowControlSide, hidden_count: usize) -> Arc<str> {
        let custom = match side {
            OverflowControlSide::Left => self.left.as_ref(),
            OverflowControlSide::Right => self.right.as_ref(),
        };
        match custom {
            Some(format) => format(hidden_count),
            None => default_overflow_control_label(side, hidden_count),
        }
    }

    pub(crate) fn width(&self, side: OverflowControlSide, hidden_count: usize) -> usize {
        UnicodeWidthStr::width(self.label(side, hidden_count).as_ref())
    }
}

#[derive(Clone, Debug)]
pub(crate) struct VisibleTab {
    pub index: usize,
    pub start: usize,
    pub end: usize,
    pub metrics: TabMetrics,
    pub clip_left: usize,
}

#[derive(Clone, Debug)]
pub(crate) struct TabViewportLayout {
    pub offset: usize,
    pub visible_tabs: Vec<VisibleTab>,
    pub hidden_left: usize,
    pub hidden_right: usize,
    pub content_start: usize,
    pub content_width: usize,
    pub left_control: Option<OverflowControl>,
    pub right_control: Option<OverflowControl>,
}

impl TabViewportLayout {
    pub(crate) fn hit_target(&self, col: usize) -> Option<DraggableTabHitTarget> {
        if let Some(left) = &self.left_control
            && col >= left.start
            && col < left.end
        {
            return Some(DraggableTabHitTarget::Overflow(OverflowControlSide::Left));
        }
        if let Some(right) = &self.right_control
            && col >= right.start
            && col < right.end
        {
            return Some(DraggableTabHitTarget::Overflow(OverflowControlSide::Right));
        }

        for tab in &self.visible_tabs {
            if col < tab.start || col >= tab.end {
                continue;
            }
            let local = col.saturating_sub(tab.start).saturating_add(tab.clip_left);
            let part = if let (Some(close_start), Some(close_end)) =
                (tab.metrics.close_start, tab.metrics.close_end)
            {
                if local >= close_start && local < close_end {
                    DraggableTabHitPart::Close
                } else {
                    DraggableTabHitPart::Body
                }
            } else {
                DraggableTabHitPart::Body
            };
            return Some(DraggableTabHitTarget::Tab(DraggableTabHit {
                index: tab.index,
                part,
            }));
        }

        None
    }
}

pub(crate) const TAB_SCROLL_STEP_CHARS: usize = 12;
pub(crate) const TAB_SCROLL_BUTTON_STEP_CHARS: usize = TAB_SCROLL_STEP_CHARS * 2;

pub(crate) struct TabDisplayOptions<'a> {
    pub variant: DraggableTabBarVariant,
    pub divider: char,
    pub accent_symbol: char,
    pub close_symbol: &'a str,
    pub show_close_buttons: bool,
    pub tab_max_width: Option<u16>,
    pub overflow: DraggableTabBarOverflow,
    pub show_file_icons: bool,
    pub file_icon_style: FileIconStyle,
    pub file_icon_palette: &'a FileIconPalette,
    pub file_icon_overrides: &'a HashMap<Arc<str>, FileIconOverride>,
    pub width_lock: Option<TabWidthLock>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TabWidthLock {
    pub index: usize,
    pub width: usize,
}

#[derive(Clone, Default)]
pub(crate) struct TabViewportOptions {
    pub scroll_offset: usize,
    pub viewport_width: usize,
    pub show_overflow_controls: bool,
    pub overflow_labels: OverflowLabels,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum DraggableTabHitTarget {
    Tab(DraggableTabHit),
    Overflow(OverflowControlSide),
}

/// A draggable tab bar suitable for editor-like UIs.
#[derive(Clone)]
pub struct DraggableTabBar {
    pub(crate) dispatch: &'static node::DraggableTabBarDispatch,
    pub(crate) tabs: Arc<[DraggableTab]>,
    pub(crate) selected: Option<usize>,
    on_action_id: Option<Callback<TabIdEvent>>,
    on_close_id: Option<Callback<TabIdEvent>>,
    on_reorder_id: Option<Callback<DraggableTabReorderIdEvent>>,
    on_transfer_id: Option<Callback<DraggableTabTransferIdEvent>>,
    selection: TabSelection,
    transfer_select: Option<Callback<TabsEvent>>,
    pub(crate) style: Style,
    pub(crate) focus_style: StyleSlot,
    pub(crate) hover_style: StyleSlot,
    pub(crate) tab_hover_style: StyleSlot,
    pub(crate) active_style: StyleSlot,
    pub(crate) close_style: Style,
    pub(crate) close_hover_style: Style,
    pub(crate) divider: char,
    pub(crate) caps: Option<(char, char)>,
    pub(crate) border: bool,
    pub(crate) border_style: BorderStyle,
    pub(crate) padding: Padding,
    pub(crate) width: Length,
    pub(crate) height: Length,
    pub(crate) variant: DraggableTabBarVariant,
    pub(crate) accent_symbol: char,
    pub(crate) active_accent_symbol: char,
    pub(crate) accent_style: Style,
    pub(crate) active_accent_style: Style,
    pub(crate) close_symbol: Arc<str>,
    pub(crate) show_close_buttons: bool,
    pub(crate) close_on_hover_only: bool,
    pub(crate) label_presentation: LabelPresentation,
    pub(crate) tab_max_width: Option<u16>,
    pub(crate) overflow: DraggableTabBarOverflow,
    pub(crate) scroll_wheel: bool,
    pub(crate) show_overflow_controls: bool,
    pub(crate) overflow_style: Style,
    pub(crate) overflow_hover_style: Style,
    pub(crate) overflow_labels: OverflowLabels,
    pub(crate) position_label: Option<PositionLabelFormatter>,
    pub(crate) empty_text: Option<Arc<str>>,
    pub(crate) empty_text_style: Style,
    pub(crate) scroll_offset: usize,
    pub(crate) show_file_icons: bool,
    pub(crate) file_icon_style: FileIconStyle,
    pub(crate) file_icon_palette: FileIconPalette,
    pub(crate) file_icon_overrides: HashMap<Arc<str>, FileIconOverride>,
    pub(crate) bar_id: Option<Arc<str>>,
    pub(crate) drag_group: Option<Arc<str>>,
    pub(crate) drop_area: Option<crate::core::element::Key>,
    pub(crate) draggable: bool,
    pub(crate) drag_preview: bool,
    pub(crate) reorder_mode: DragReorderMode,
    pub(crate) drag_threshold: u16,
    pub(crate) on_select: Option<Callback<TabsEvent>>,
    pub(crate) on_action: Option<Callback<DraggableTabActionEvent>>,
    pub(crate) on_close: Option<Callback<DraggableTabCloseEvent>>,
    pub(crate) on_reorder: Option<Callback<DraggableTabReorderEvent>>,
    pub(crate) on_transfer: Option<Callback<DraggableTabTransferEvent>>,
    pub(crate) on_drag_start: Option<Callback<DraggableTabDragStartEvent>>,
    pub(crate) on_drag_end: Option<Callback<DraggableTabDragEndEvent>>,
    pub(crate) on_drag_outside: Option<Callback<DraggableTabDragOutsideEvent>>,
    pub(crate) on_click: Option<Callback<MouseEvent>>,
    pub(crate) on_context_menu: Option<Callback<(Option<usize>, MouseEvent)>>,
    pub(crate) on_key: Option<KeyHandler>,
    pub(crate) disabled: bool,
    pub(crate) disabled_style: Style,
    pub(crate) focusable: bool,
    pub(crate) tab_stop: bool,
    pub(crate) on_focus: Option<Callback<()>>,
    pub(crate) on_blur: Option<Callback<()>>,
}

impl Default for DraggableTabBar {
    fn default() -> Self {
        Self {
            dispatch: &node::DRAGGABLE_TAB_BAR_DISPATCH,
            tabs: Arc::default(),
            selected: Some(0),
            on_action_id: None,
            on_close_id: None,
            on_reorder_id: None,
            on_transfer_id: None,
            selection: TabSelection::default(),
            transfer_select: None,
            style: Style::default(),
            focus_style: StyleSlot::Inherit,
            hover_style: StyleSlot::Inherit,
            tab_hover_style: StyleSlot::Inherit,
            active_style: StyleSlot::Inherit,
            close_style: Style::default(),
            close_hover_style: Style::default(),
            divider: '│',
            caps: None,
            border: false,
            border_style: BorderStyle::Plain,
            padding: Padding::default(),
            width: Length::Flex(1),
            height: Length::Auto,
            variant: DraggableTabBarVariant::Bordered,
            accent_symbol: '▏',
            active_accent_symbol: '▎',
            accent_style: Style::default(),
            active_accent_style: Style::default(),
            close_symbol: Arc::from(""),
            show_close_buttons: true,
            close_on_hover_only: false,
            label_presentation: LabelPresentation::default(),
            tab_max_width: None,
            overflow: DraggableTabBarOverflow::Scroll,
            scroll_wheel: true,
            show_overflow_controls: true,
            overflow_style: Style::default(),
            overflow_hover_style: Style::default(),
            overflow_labels: OverflowLabels::default(),
            position_label: None,
            empty_text: None,
            empty_text_style: Style::default(),
            scroll_offset: 0,
            show_file_icons: false,
            file_icon_style: FileIconStyle::NerdFont,
            file_icon_palette: FileIconPalette::default(),
            file_icon_overrides: HashMap::new(),
            bar_id: None,
            drag_group: None,
            drop_area: None,
            draggable: true,
            drag_preview: true,
            reorder_mode: DragReorderMode::Live,
            drag_threshold: 1,
            on_select: None,
            on_action: None,
            on_close: None,
            on_reorder: None,
            on_transfer: None,
            on_drag_start: None,
            on_drag_end: None,
            on_drag_outside: None,
            on_click: None,
            on_context_menu: None,
            on_key: None,
            disabled: false,
            disabled_style: Style::default(),
            focusable: false,
            tab_stop: true,
            on_focus: None,
            on_blur: None,
        }
    }
}

impl DraggableTabBar {
    /// Create an empty draggable tab bar.
    pub fn new() -> Self {
        Self::default()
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
            width_lock: None,
        }
    }

    /// Replace tabs.
    pub fn tabs<I>(mut self, tabs: I) -> Self
    where
        I: IntoIterator<Item = DraggableTab>,
    {
        self.tabs = tabs.into_iter().collect::<Vec<_>>().into();
        self
    }

    /// Add one tab.
    pub fn tab(mut self, tab: impl Into<DraggableTab>) -> Self {
        let mut tabs = self.tabs.to_vec();
        tabs.push(tab.into());
        self.tabs = tabs.into();
        self
    }

    /// Set selected tab index.
    ///
    /// Pass `None` for no highlighted tab. Bare integers still work via
    /// `From<T> for Option<T>` (`bar.selected(0)`).
    pub fn selected(mut self, selected: impl Into<Option<usize>>) -> Self {
        self.selection.by_index = true;
        self.selected = selected.into();
        self
    }

    /// Control by ID, including explicit `None`. Takes precedence over `selected`.
    pub fn selected_id(mut self, id: impl Into<Option<ItemId>>) -> Self {
        self.selection.by_id = Some(id.into());
        self
    }

    /// Report a selection request with the item's unique ID and current index.
    pub fn on_select_id(mut self, cb: Callback<TabIdEvent>) -> Self {
        self.selection.callback = Some(cb);
        self
    }

    /// Set base style.
    pub fn style(mut self, style: Style) -> Self {
        self.style = style;
        self
    }

    /// Set focus style for the whole widget.
    pub fn focus_style(mut self, style: Style) -> Self {
        self.focus_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the active theme's focus style with additional fields.
    pub fn extend_focus_style(mut self, style: Style) -> Self {
        self.focus_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit focus style from the active theme.
    pub fn inherit_focus_style(mut self) -> Self {
        self.focus_style = StyleSlot::Inherit;
        self
    }

    /// Set the focus style slot directly.
    pub fn focus_style_slot(mut self, slot: StyleSlot) -> Self {
        self.focus_style = slot;
        self
    }

    /// Set hover style for the whole widget.
    pub fn hover_style(mut self, style: Style) -> Self {
        self.hover_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the active theme's hover style with additional fields.
    pub fn extend_hover_style(mut self, style: Style) -> Self {
        self.hover_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit hover style from the active theme.
    pub fn inherit_hover_style(mut self) -> Self {
        self.hover_style = StyleSlot::Inherit;
        self
    }

    /// Set the hover style slot directly.
    pub fn hover_style_slot(mut self, slot: StyleSlot) -> Self {
        self.hover_style = slot;
        self
    }

    /// Set style for hovered tab.
    pub fn tab_hover_style(mut self, style: Style) -> Self {
        self.tab_hover_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the active theme's tab hover style with additional fields.
    pub fn extend_tab_hover_style(mut self, style: Style) -> Self {
        self.tab_hover_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit tab hover style from the active theme.
    pub fn inherit_tab_hover_style(mut self) -> Self {
        self.tab_hover_style = StyleSlot::Inherit;
        self
    }

    /// Set the tab hover style slot directly.
    pub fn tab_hover_style_slot(mut self, slot: StyleSlot) -> Self {
        self.tab_hover_style = slot;
        self
    }

    /// Set active tab style.
    pub fn active_style(mut self, style: Style) -> Self {
        self.active_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the active theme's active-tab style with additional fields.
    pub fn extend_active_style(mut self, style: Style) -> Self {
        self.active_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit active-tab style from the active theme.
    pub fn inherit_active_style(mut self) -> Self {
        self.active_style = StyleSlot::Inherit;
        self
    }

    /// Set the active-tab style slot directly.
    pub fn active_style_slot(mut self, slot: StyleSlot) -> Self {
        self.active_style = slot;
        self
    }

    /// Set close symbol style.
    pub fn close_style(mut self, style: Style) -> Self {
        self.close_style = style;
        self
    }

    /// Set close symbol hover style.
    pub fn close_hover_style(mut self, style: Style) -> Self {
        self.close_hover_style = style;
        self
    }

    /// Set divider character for bordered variant.
    pub fn divider(mut self, ch: char) -> Self {
        self.divider = ch;
        self
    }

    /// Set the `(left, right)` end-cap glyphs drawn around the active and hovered tabs.
    ///
    /// Each cap replaces one of the tab's two padding cells, so the tab keeps its measured width
    /// and hit region. The glyphs are painted in the tab's own background color over the strip
    /// background, so the tab reads as a rounded or pointed pill. Pass
    /// [`crate::widgets::CapStyle::chars`] for a named or custom set.
    /// `None` (the default) keeps flat space padding on every tab.
    ///
    /// A tab falls back to flat padding when its background matches the strip's, or when either cap
    /// is not exactly one cell wide. A tab clipped by horizontal scroll keeps the cap on its visible
    /// end, and the viewport edge cuts the other end square. Label
    /// ellipsis from [`Self::tab_max_width`] or [`DraggableTabBarOverflow::ShrinkThenScroll`]
    /// does not drop caps, because those shrink the label, not the padding cells. Caps must be
    /// single-width because a wider glyph would push later tabs off the columns the widget
    /// hit-tests against. On [`DraggableTabBarVariant::FrameLine`], a shaped tab draws the accent
    /// marker outside the pill on the strip (no tab background); caps wrap the padding cells like
    /// [`DraggableTabBarVariant::Bordered`]. A dragged snapshot keeps the destination background on
    /// those cap and accent cells so the float reads as a pill, not a strip-colored rectangle.
    pub fn caps(mut self, caps: Option<(char, char)>) -> Self {
        self.caps = caps;
        self
    }

    /// Draw outer border.
    pub fn border(mut self, border: bool) -> Self {
        self.border = border;
        self
    }

    /// Set border style.
    pub fn border_style(mut self, border_style: BorderStyle) -> Self {
        self.border_style = border_style;
        self
    }

    /// Set padding.
    pub fn padding(mut self, padding: impl Into<Padding>) -> Self {
        self.padding = padding.into();
        self
    }

    /// Set requested width.
    pub fn width(mut self, width: Length) -> Self {
        self.width = width;
        self
    }

    /// Set requested height.
    pub fn height(mut self, height: Length) -> Self {
        self.height = height;
        self
    }

    /// Set visual variant.
    pub fn variant(mut self, variant: DraggableTabBarVariant) -> Self {
        self.variant = variant;
        self
    }

    /// Set left accent symbol for frame-line variant.
    pub fn accent_symbol(mut self, symbol: char) -> Self {
        self.accent_symbol = symbol;
        self
    }

    /// Set active tab accent symbol for frame-line variant.
    pub fn active_accent_symbol(mut self, symbol: char) -> Self {
        self.active_accent_symbol = symbol;
        self
    }

    /// Set inactive accent style for frame-line variant.
    pub fn accent_style(mut self, style: Style) -> Self {
        self.accent_style = style;
        self
    }

    /// Set active accent style for frame-line variant.
    pub fn active_accent_style(mut self, style: Style) -> Self {
        self.active_accent_style = style;
        self
    }

    /// Set close symbol.
    pub fn close_symbol(mut self, symbol: impl Into<Arc<str>>) -> Self {
        self.close_symbol = symbol.into();
        self
    }

    /// Toggle rendering of close buttons for closeable tabs.
    pub fn show_close_buttons(mut self, show: bool) -> Self {
        self.show_close_buttons = show;
        self
    }

    /// Show close symbols only while the tab is hovered.
    ///
    /// Layout width remains stable (close slot is reserved) to avoid jitter.
    pub fn close_on_hover_only(mut self, only_on_hover: bool) -> Self {
        self.close_on_hover_only = only_on_hover;
        self
    }

    /// Scroll truncated tab titles after a brief hover, without resizing the tab.
    pub fn hover_marquee(mut self, enabled: bool) -> Self {
        self.label_presentation.marquee = Marquee::from(enabled).trigger(MarqueeTrigger::Hover);
        self
    }

    /// Set how tab labels use their allotted columns.
    ///
    /// Labels occupy one row, so [`crate::Overflow::Auto`] and [`crate::Overflow::Wrap`]
    /// use ellipsis at rest. Effects apply to the label after the tab's own effects.
    /// The bar's viewport clips the result without moving the label's effect edges.
    pub fn label_presentation(mut self, presentation: LabelPresentation) -> Self {
        self.label_presentation = presentation;
        self
    }

    /// Clamp the allotted per-tab label width.
    pub fn tab_max_width(mut self, width: Option<u16>) -> Self {
        self.tab_max_width = width;
        self
    }

    /// Set tab overflow behavior.
    pub fn overflow(mut self, overflow: DraggableTabBarOverflow) -> Self {
        self.overflow = overflow;
        self
    }

    /// Enable mouse wheel horizontal scrolling.
    pub fn scroll_wheel(mut self, enabled: bool) -> Self {
        self.scroll_wheel = enabled;
        self
    }

    /// Show overflow controls when tabs are clipped horizontally.
    pub fn show_overflow_controls(mut self, show: bool) -> Self {
        self.show_overflow_controls = show;
        self
    }

    /// Set style for overflow controls.
    pub fn overflow_style(mut self, style: Style) -> Self {
        self.overflow_style = style;
        self
    }

    /// Set hover style for overflow controls.
    pub fn overflow_hover_style(mut self, style: Style) -> Self {
        self.overflow_hover_style = style;
        self
    }

    /// Set a custom label for the left overflow control.
    ///
    /// The formatter receives the number of tabs hidden to the left. Any padding
    /// around the glyphs must be part of the returned string, and the rendered
    /// width is measured from it, so wider labels shrink the tab area accordingly.
    pub fn overflow_left_label<F>(mut self, formatter: F) -> Self
    where
        F: Fn(usize) -> Arc<str> + 'static,
    {
        self.overflow_labels.left = Some(Arc::new(formatter));
        self
    }

    /// Set a custom label for the right overflow control.
    ///
    /// The formatter receives the number of tabs hidden to the right. See
    /// [`DraggableTabBar::overflow_left_label`] for padding and width semantics.
    pub fn overflow_right_label<F>(mut self, formatter: F) -> Self
    where
        F: Fn(usize) -> Arc<str> + 'static,
    {
        self.overflow_labels.right = Some(Arc::new(formatter));
        self
    }

    /// Draw each tab's label from its position in the strip.
    ///
    /// The formatter receives a tab's zero-based position and the label it was created with, and
    /// returns the text the tab draws, which is also what the bar measures and hit-tests. Use it
    /// for labels that name a slot rather than the tab, such as a number. While a
    /// [`DragReorderMode::OnDrop`] drag previews a new order, each tab is formatted again at the
    /// position the preview draws it in, so slot labels follow the preview.
    pub fn position_label<F>(mut self, formatter: F) -> Self
    where
        F: Fn(usize, &str) -> Arc<str> + 'static,
    {
        self.position_label = Some(Arc::new(formatter));
        self
    }

    /// Set placeholder text shown when the bar has no tabs.
    ///
    /// The placeholder is left-aligned inside the bar's padding, truncated with an
    /// ellipsis when wider than the available width, and is not interactive. Leave
    /// unset (`None`) to keep the empty bar blank aside from its border/background.
    pub fn empty_text(mut self, text: impl Into<Arc<str>>) -> Self {
        self.empty_text = Some(text.into());
        self
    }

    /// Set style for the empty-state placeholder text.
    ///
    /// Patched onto the resolved bar style (including disabled/focus/hover).
    pub fn empty_text_style(mut self, style: Style) -> Self {
        self.empty_text_style = style;
        self
    }

    /// Set the initial horizontal scroll offset, in columns.
    ///
    /// Left at `0`, a newly mounted bar scrolls to its active tab instead.
    pub fn scroll_offset(mut self, offset: usize) -> Self {
        self.scroll_offset = offset;
        self
    }

    /// Enable automatic file icons before tab titles.
    pub fn show_file_icons(mut self, show: bool) -> Self {
        self.show_file_icons = show;
        self
    }

    /// Set file icon style used by automatic tab icons.
    pub fn file_icon_style(mut self, style: FileIconStyle) -> Self {
        self.file_icon_style = style;
        self
    }

    /// Set file icon palette used by automatic tab icons.
    pub fn file_icon_palette(mut self, palette: FileIconPalette) -> Self {
        self.file_icon_palette = palette;
        self
    }

    /// Add file icon override by filename or extension.
    pub fn file_icon_override(
        mut self,
        pattern: impl Into<Arc<str>>,
        icon: impl Into<Arc<str>>,
        color: Option<Color>,
    ) -> Self {
        self.file_icon_overrides.insert(
            pattern.into(),
            FileIconOverride {
                icon: icon.into(),
                color,
            },
        );
        self
    }

    /// Set a stable identifier for this tab bar.
    ///
    /// Required for cross-bar tab transfers.
    pub fn bar_id(mut self, id: impl Into<Arc<str>>) -> Self {
        self.bar_id = Some(id.into());
        self
    }

    /// Set drag group for cross-bar transfers.
    ///
    /// Tabs can transfer only between bars with the same group.
    pub fn drag_group(mut self, group: impl Into<Arc<str>>) -> Self {
        self.drag_group = Some(group.into());
        self
    }

    /// Accept cross-bar transfers over a keyed ancestor container, including its body.
    ///
    /// The ancestor must contain this bar and carry the supplied `.key(...)`.
    /// Body transfers append before trailing action items; the bar chooses an insertion index.
    /// Register exactly one bar per ancestor. Ambiguous bodies ignore transfers; strips still work.
    /// Hovering this bar's own body never reorders its tabs.
    pub fn drop_area(mut self, key: impl Into<crate::core::element::Key>) -> Self {
        self.drop_area = Some(key.into());
        self
    }

    /// Toggle drag reordering.
    pub fn draggable(mut self, draggable: bool) -> Self {
        self.draggable = draggable;
        self
    }

    /// Show a floating snapshot of the tab near the pointer while dragging (default: `true`).
    ///
    /// Cap cells (and a FrameLine accent) keep the destination background, so the float reads as a
    /// pill instead of a strip-colored rectangle.
    pub fn drag_preview(mut self, enabled: bool) -> Self {
        self.drag_preview = enabled;
        self
    }

    /// Set drag reorder mode.
    pub fn reorder_mode(mut self, mode: DragReorderMode) -> Self {
        self.reorder_mode = mode;
        self
    }

    /// Set drag start threshold in terminal cells along either axis.
    pub fn drag_threshold(mut self, threshold: u16) -> Self {
        self.drag_threshold = threshold;
        self
    }

    /// Callback fired when the selected tab changes.
    pub fn on_select(mut self, cb: Callback<TabsEvent>) -> Self {
        self.on_select = Some(cb);
        self
    }

    /// Callback fired when an action tab is clicked.
    pub fn on_action(mut self, cb: Callback<DraggableTabActionEvent>) -> Self {
        self.on_action = Some(cb);
        self
    }

    /// Report a action request with the source item's unique ID.
    pub fn on_action_id(mut self, cb: Callback<TabIdEvent>) -> Self {
        self.on_action_id = Some(cb);
        self
    }

    /// Callback fired when a closeable tab is closed via its close button or middle-click.
    pub fn on_close(mut self, cb: Callback<DraggableTabCloseEvent>) -> Self {
        self.on_close = Some(cb);
        self
    }

    /// Report a close request with the source item's unique ID.
    pub fn on_close_id(mut self, cb: Callback<TabIdEvent>) -> Self {
        self.on_close_id = Some(cb);
        self
    }

    /// Callback fired when tab order changes.
    pub fn on_reorder(mut self, cb: Callback<DraggableTabReorderEvent>) -> Self {
        self.on_reorder = Some(cb);
        self
    }

    /// Report a reorder request with the source item's unique ID.
    pub fn on_reorder_id(mut self, cb: Callback<DraggableTabReorderIdEvent>) -> Self {
        self.on_reorder_id = Some(cb);
        self
    }

    /// Callback fired when a tab is moved between connected bars.
    pub fn on_transfer(mut self, cb: Callback<DraggableTabTransferEvent>) -> Self {
        self.on_transfer = Some(cb);
        self
    }

    /// Report a transfer request with the source item's unique ID.
    pub fn on_transfer_id(mut self, cb: Callback<DraggableTabTransferIdEvent>) -> Self {
        self.on_transfer_id = Some(cb);
        self
    }

    /// Callback fired when a tab drag crosses its threshold and starts.
    pub fn on_drag_start(mut self, cb: Callback<DraggableTabDragStartEvent>) -> Self {
        self.on_drag_start = Some(cb);
        self
    }

    /// Callback fired when an active tab drag ends (after any drop or cancel).
    ///
    /// Stays on the bar that started the drag. The event reports the tab's current bar and index.
    pub fn on_drag_end(mut self, cb: Callback<DraggableTabDragEndEvent>) -> Self {
        self.on_drag_end = Some(cb);
        self
    }

    /// Callback fired on each move of a tab drag while the pointer is outside the window, where a
    /// host with windows can carry the tab on. See [`DraggableTabDragOutsideEvent`].
    pub fn on_drag_outside(mut self, cb: Callback<DraggableTabDragOutsideEvent>) -> Self {
        self.on_drag_outside = Some(cb);
        self
    }

    /// Set on-click handler.
    pub fn on_click(mut self, cb: Callback<MouseEvent>) -> Self {
        self.on_click = Some(cb);
        self
    }

    /// Handle right-button presses with the hit tab index and content coordinates.
    /// Empty space and overflow controls report `None`. Does not select the tab.
    pub fn on_context_menu(mut self, cb: Callback<(Option<usize>, MouseEvent)>) -> Self {
        self.on_context_menu = Some(cb);
        self
    }

    /// Report the hit tab's unique ID and index, or `None` on empty strip space or chrome.
    /// Tabs without a unique ID only trigger the original `on_context_menu` callback.
    pub fn on_context_menu_id(mut self, cb: Callback<(Option<TabIdEvent>, MouseEvent)>) -> Self {
        self.selection.on_context_menu = Some(cb);
        self
    }

    /// Set on-key handler.
    pub fn on_key(mut self, handler: KeyHandler) -> Self {
        self.on_key = Some(handler);
        self
    }

    /// Set disabled state.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Set disabled style.
    pub fn disabled_style(mut self, style: Style) -> Self {
        self.disabled_style = style;
        self
    }

    /// Control whether node is focusable.
    pub fn focusable(mut self, focusable: bool) -> Self {
        self.focusable = focusable;
        self
    }

    /// Control whether the node participates in tab traversal.
    pub fn tab_stop(mut self, tab_stop: bool) -> Self {
        self.tab_stop = tab_stop;
        self
    }

    /// Set the callback fired when the node gains focus.
    pub fn on_focus(mut self, cb: Callback<()>) -> Self {
        self.on_focus = Some(cb);
        self
    }

    /// Set the callback fired when the node loses focus.
    pub fn on_blur(mut self, cb: Callback<()>) -> Self {
        self.on_blur = Some(cb);
        self
    }

    #[cfg(test)]
    pub(crate) fn content_width(
        tabs: &[DraggableTab],
        variant: DraggableTabBarVariant,
        divider: char,
        accent_symbol: char,
        close_symbol: &str,
        show_close_buttons: bool,
    ) -> usize {
        Self::content_width_with_options(
            tabs,
            &TabDisplayOptions {
                variant,
                divider,
                accent_symbol,
                close_symbol,
                show_close_buttons,
                tab_max_width: None,
                overflow: DraggableTabBarOverflow::Scroll,
                show_file_icons: false,
                file_icon_style: FileIconStyle::NerdFont,
                file_icon_palette: &FileIconPalette::default(),
                file_icon_overrides: &HashMap::new(),
                width_lock: None,
            },
        )
    }

    pub(crate) fn content_width_with_options(
        tabs: &[DraggableTab],
        opts: &TabDisplayOptions<'_>,
    ) -> usize {
        let mut width = 0usize;
        for (i, tab) in tabs.iter().enumerate() {
            width = width.saturating_add(tab_metrics_with_options(tab, opts).width);
            if i + 1 < tabs.len() {
                width = width.saturating_add(separator_width(opts.variant, opts.divider));
            }
        }
        width
    }

    pub(crate) fn content_width_for_viewport(
        tabs: &[DraggableTab],
        opts: &TabDisplayOptions<'_>,
        viewport_width: usize,
    ) -> usize {
        let metrics = tab_metrics_for_viewport(tabs, opts, Some(viewport_width));
        total_width_for_metrics(&metrics, opts)
    }

    #[cfg(test)]
    pub(crate) fn hit_at_col(
        tabs: &[DraggableTab],
        variant: DraggableTabBarVariant,
        divider: char,
        accent_symbol: char,
        close_symbol: &str,
        show_close_buttons: bool,
        col: usize,
    ) -> Option<DraggableTabHit> {
        Self::hit_at_col_with_options(
            tabs,
            &TabDisplayOptions {
                variant,
                divider,
                accent_symbol,
                close_symbol,
                show_close_buttons,
                tab_max_width: None,
                overflow: DraggableTabBarOverflow::Scroll,
                show_file_icons: false,
                file_icon_style: FileIconStyle::NerdFont,
                file_icon_palette: &FileIconPalette::default(),
                file_icon_overrides: &HashMap::new(),
                width_lock: None,
            },
            col,
        )
    }

    #[cfg(test)]
    pub(crate) fn hit_at_col_with_options(
        tabs: &[DraggableTab],
        opts: &TabDisplayOptions<'_>,
        col: usize,
    ) -> Option<DraggableTabHit> {
        let mut x = 0usize;
        for (i, tab) in tabs.iter().enumerate() {
            let metrics = tab_metrics_with_options(tab, opts);
            let end = x.saturating_add(metrics.width);
            if col < end {
                let part = if let (Some(close_start), Some(close_end)) =
                    (metrics.close_start, metrics.close_end)
                {
                    let c_start = x.saturating_add(close_start);
                    let c_end = x.saturating_add(close_end);
                    if col >= c_start && col < c_end {
                        DraggableTabHitPart::Close
                    } else {
                        DraggableTabHitPart::Body
                    }
                } else {
                    DraggableTabHitPart::Body
                };
                return Some(DraggableTabHit { index: i, part });
            }
            x = end;

            if i + 1 < tabs.len() {
                let sep_w = separator_width(opts.variant, opts.divider);
                if col < x.saturating_add(sep_w) {
                    return match opts.variant {
                        DraggableTabBarVariant::Bordered => None,
                        DraggableTabBarVariant::FrameLine => Some(DraggableTabHit {
                            index: i,
                            part: DraggableTabHitPart::Body,
                        }),
                    };
                }
                x = x.saturating_add(sep_w);
            }
        }

        None
    }

    #[cfg(test)]
    pub(crate) fn reorder_index_at_col(
        tabs: &[DraggableTab],
        variant: DraggableTabBarVariant,
        divider: char,
        accent_symbol: char,
        close_symbol: &str,
        show_close_buttons: bool,
        col: usize,
    ) -> Option<usize> {
        Self::reorder_index_at_col_with_options(
            tabs,
            &TabDisplayOptions {
                variant,
                divider,
                accent_symbol,
                close_symbol,
                show_close_buttons,
                tab_max_width: None,
                overflow: DraggableTabBarOverflow::Scroll,
                show_file_icons: false,
                file_icon_style: FileIconStyle::NerdFont,
                file_icon_palette: &FileIconPalette::default(),
                file_icon_overrides: &HashMap::new(),
                width_lock: None,
            },
            col,
        )
    }

    #[cfg(test)]
    pub(crate) fn reorder_index_at_col_with_options(
        tabs: &[DraggableTab],
        opts: &TabDisplayOptions<'_>,
        col: usize,
    ) -> Option<usize> {
        let metrics = tab_metrics_for_viewport(tabs, opts, None);
        Self::reorder_index_at_col_with_metrics(tabs, opts, &metrics, col)
    }

    fn reorder_index_at_col_with_metrics(
        tabs: &[DraggableTab],
        opts: &TabDisplayOptions<'_>,
        metrics: &[TabMetrics],
        col: usize,
    ) -> Option<usize> {
        let mut x = 0usize;
        let len = tabs.len();
        for (i, metrics) in metrics.iter().enumerate() {
            let end = x.saturating_add(metrics.width);
            if col < end {
                return Some(i);
            }
            x = end;

            if i + 1 < len {
                let sep_w = separator_width(opts.variant, opts.divider);
                if col < x.saturating_add(sep_w) {
                    return Some((i + 1).min(len.saturating_sub(1)));
                }
                x = x.saturating_add(sep_w);
            }
        }
        None
    }

    #[cfg(test)]
    pub(crate) fn adjacent_reorder_target(
        tabs: &[DraggableTab],
        opts: &TabDisplayOptions<'_>,
        current_index: usize,
        col: usize,
    ) -> Option<usize> {
        Self::adjacent_reorder_target_with_options(tabs, opts, current_index, col)
    }

    #[cfg(test)]
    pub(crate) fn adjacent_reorder_target_with_options(
        tabs: &[DraggableTab],
        opts: &TabDisplayOptions<'_>,
        current_index: usize,
        col: usize,
    ) -> Option<usize> {
        let metrics = tab_metrics_for_viewport(tabs, opts, None);
        Self::adjacent_reorder_target_with_metrics(tabs, opts, &metrics, current_index, col)
    }

    fn adjacent_reorder_target_with_metrics(
        tabs: &[DraggableTab],
        opts: &TabDisplayOptions<'_>,
        metrics: &[TabMetrics],
        current_index: usize,
        col: usize,
    ) -> Option<usize> {
        if tabs.is_empty() || current_index >= tabs.len() {
            return None;
        }

        let (run_start, run_end) = reorderable_run(tabs, current_index)?;
        if current_index >= metrics.len() {
            return None;
        }

        let mut starts = Vec::with_capacity(metrics.len());
        let mut widths = Vec::with_capacity(metrics.len());
        let mut x = 0usize;
        for (i, tab_metrics) in metrics.iter().enumerate() {
            starts.push(x);
            widths.push(tab_metrics.width);
            x = x.saturating_add(tab_metrics.width);
            if i + 1 < metrics.len() {
                x = x.saturating_add(separator_width(opts.variant, opts.divider));
            }
        }

        let midpoint = |idx: usize| -> usize { starts[idx].saturating_add(widths[idx] / 2) };

        let mut position = current_index;
        while position < run_end && col >= midpoint(position + 1) {
            position += 1;
        }
        while position > run_start && col < midpoint(position - 1) {
            position -= 1;
        }

        (position != current_index).then_some(position)
    }

    pub(crate) fn viewport_layout(
        tabs: &[DraggableTab],
        opts: &TabDisplayOptions<'_>,
        vp: &TabViewportOptions,
    ) -> TabViewportLayout {
        let len = tabs.len();
        if len == 0 || vp.viewport_width == 0 {
            return TabViewportLayout {
                offset: 0,
                visible_tabs: Vec::new(),
                hidden_left: 0,
                hidden_right: 0,
                content_start: 0,
                content_width: 0,
                left_control: None,
                right_control: None,
            };
        }

        let (runs, total_width) = tab_runs_for_viewport(tabs, opts, Some(vp.viewport_width));

        let requested_offset = vp.scroll_offset;
        let mut offset = vp.scroll_offset;
        let mut align_right = false;
        let mut left_width = 0usize;
        let mut right_width = 0usize;
        let mut visible_tabs = Vec::new();
        let mut hidden_left = 0usize;
        let mut hidden_right = 0usize;

        for _ in 0..8 {
            visible_tabs.clear();
            let mut available = vp.viewport_width.saturating_sub(left_width + right_width);
            if available == 0 {
                if right_width > 0 {
                    right_width = 0;
                    available = vp.viewport_width.saturating_sub(left_width);
                } else if left_width > 0 {
                    left_width = 0;
                    available = vp.viewport_width;
                }
            }

            let max_scroll = total_width.saturating_sub(available);
            if align_right || requested_offset >= max_scroll {
                align_right = true;
                offset = max_scroll;
            } else {
                offset = requested_offset.min(max_scroll);
            }
            let view_start = offset;
            let view_end = view_start.saturating_add(available);

            hidden_left = 0;
            hidden_right = 0;
            for (idx, (start, end, metrics)) in runs.iter().enumerate() {
                if *end <= view_start {
                    hidden_left = idx.saturating_add(1);
                    continue;
                }
                if *start >= view_end {
                    hidden_right = len.saturating_sub(idx);
                    break;
                }

                let visible_start = (*start).max(view_start);
                let visible_end = (*end).min(view_end);
                if visible_start >= visible_end {
                    continue;
                }

                if visible_start > *start {
                    hidden_left = idx.saturating_add(1);
                }

                visible_tabs.push(VisibleTab {
                    index: idx,
                    start: visible_start.saturating_sub(view_start),
                    end: visible_end.saturating_sub(view_start),
                    metrics: *metrics,
                    clip_left: visible_start.saturating_sub(*start),
                });

                if visible_end < *end {
                    hidden_right = len.saturating_sub(idx);
                    break;
                }
            }

            if visible_tabs.is_empty() && offset > 0 {
                offset = offset.saturating_sub(1);
                continue;
            }

            if hidden_right == 0 {
                hidden_right = if let Some(last) = visible_tabs.last() {
                    len.saturating_sub(last.index + 1)
                } else {
                    len.saturating_sub(offset)
                };
            }

            let next_left = if vp.show_overflow_controls && hidden_left > 0 {
                vp.overflow_labels
                    .width(OverflowControlSide::Left, hidden_left)
            } else {
                0
            };
            let next_right = if vp.show_overflow_controls && hidden_right > 0 {
                vp.overflow_labels
                    .width(OverflowControlSide::Right, hidden_right)
            } else {
                0
            };

            if next_left == left_width && next_right == right_width {
                break;
            }

            left_width = next_left;
            right_width = next_right;
        }

        let content_start = left_width.min(vp.viewport_width);
        let content_width = vp.viewport_width.saturating_sub(left_width + right_width);

        let mut shifted_tabs = Vec::with_capacity(visible_tabs.len());
        for tab in visible_tabs {
            shifted_tabs.push(VisibleTab {
                start: tab.start.saturating_add(content_start),
                end: tab.end.saturating_add(content_start),
                ..tab
            });
        }

        let left_control = if left_width > 0 {
            Some(OverflowControl {
                start: 0,
                end: left_width,
                label: vp
                    .overflow_labels
                    .label(OverflowControlSide::Left, hidden_left),
            })
        } else {
            None
        };

        let right_control = if right_width > 0 {
            let start = vp.viewport_width.saturating_sub(right_width);
            Some(OverflowControl {
                start,
                end: vp.viewport_width,
                label: vp
                    .overflow_labels
                    .label(OverflowControlSide::Right, hidden_right),
            })
        } else {
            None
        };

        TabViewportLayout {
            offset,
            visible_tabs: shifted_tabs,
            hidden_left,
            hidden_right,
            content_start,
            content_width,
            left_control,
            right_control,
        }
    }

    pub(crate) fn hit_target_at_view_col(
        tabs: &[DraggableTab],
        opts: &TabDisplayOptions<'_>,
        vp: &TabViewportOptions,
        col: usize,
    ) -> Option<DraggableTabHitTarget> {
        Self::viewport_layout(tabs, opts, vp).hit_target(col)
    }

    pub(crate) fn global_col_from_view_col(
        tabs: &[DraggableTab],
        opts: &TabDisplayOptions<'_>,
        vp: &TabViewportOptions,
        col: usize,
    ) -> Option<usize> {
        let layout = Self::viewport_layout(tabs, opts, vp);

        if col < layout.content_start
            || col >= layout.content_start.saturating_add(layout.content_width)
        {
            return None;
        }

        let view_col = col.saturating_sub(layout.content_start);
        Some(layout.offset.saturating_add(view_col))
    }

    pub(crate) fn reorder_index_at_view_col(
        tabs: &[DraggableTab],
        opts: &TabDisplayOptions<'_>,
        vp: &TabViewportOptions,
        col: usize,
    ) -> Option<usize> {
        let global_col = Self::global_col_from_view_col(tabs, opts, vp, col)?;
        let metrics = tab_metrics_for_viewport(tabs, opts, Some(vp.viewport_width));
        Self::reorder_index_at_col_with_metrics(tabs, opts, &metrics, global_col)
    }

    pub(crate) fn adjacent_reorder_target_at_view_col(
        tabs: &[DraggableTab],
        opts: &TabDisplayOptions<'_>,
        vp: &TabViewportOptions,
        current_index: usize,
        col: usize,
    ) -> Option<usize> {
        let global_col = Self::global_col_from_view_col(tabs, opts, vp, col)?;
        let metrics = tab_metrics_for_viewport(tabs, opts, Some(vp.viewport_width));
        Self::adjacent_reorder_target_with_metrics(tabs, opts, &metrics, current_index, global_col)
    }

    pub(crate) fn scroll_offset_for_step(
        tabs: &[DraggableTab],
        opts: &TabDisplayOptions<'_>,
        vp: &TabViewportOptions,
        step_right: bool,
        step_chars: usize,
    ) -> usize {
        if tabs.is_empty() || vp.viewport_width == 0 {
            return 0;
        }

        let layout = Self::viewport_layout(tabs, opts, vp);
        let current = layout.offset;

        if (step_right && layout.hidden_right == 0) || (!step_right && layout.hidden_left == 0) {
            return current;
        }

        let step = step_chars.max(1);
        let requested = if step_right {
            current.saturating_add(step)
        } else {
            current.saturating_sub(step)
        };

        let canonical = Self::viewport_layout(
            tabs,
            opts,
            &TabViewportOptions {
                scroll_offset: requested,
                ..vp.clone()
            },
        )
        .offset;

        if canonical != current {
            return canonical;
        }

        if step_right {
            let total_width = Self::content_width_for_viewport(tabs, opts, vp.viewport_width);
            return Self::viewport_layout(
                tabs,
                opts,
                &TabViewportOptions {
                    scroll_offset: total_width.saturating_sub(1),
                    ..vp.clone()
                },
            )
            .offset;
        }

        0
    }

    pub(crate) fn scroll_offset_to_reveal_tab(
        tabs: &[DraggableTab],
        opts: &TabDisplayOptions<'_>,
        vp: &TabViewportOptions,
        tab_index: usize,
    ) -> usize {
        if tabs.is_empty() || vp.viewport_width == 0 {
            return 0;
        }
        let target = tab_index.min(tabs.len().saturating_sub(1));
        let metrics = tab_metrics_for_viewport(tabs, opts, Some(vp.viewport_width));
        let target_start = tabs_prefix_width_from_metrics(&metrics, opts, target);
        let target_width = metrics[target].width;
        let target_end = target_start.saturating_add(target_width);

        let mut offset = vp.scroll_offset;
        for _ in 0..8 {
            let layout = Self::viewport_layout(
                tabs,
                opts,
                &TabViewportOptions {
                    scroll_offset: offset,
                    ..vp.clone()
                },
            );
            let view_start = layout.offset;
            let view_end = view_start.saturating_add(layout.content_width);

            let next = if target_width > layout.content_width || target_start < view_start {
                target_start
            } else if target_end > view_end {
                target_end.saturating_sub(layout.content_width)
            } else {
                return view_start;
            };

            if next == offset {
                return layout.offset;
            }
            offset = next;
        }

        offset
    }
}

pub(crate) fn is_selectable_tab(tab: &DraggableTab) -> bool {
    !tab.disabled && tab.kind == DraggableTabKind::Tab
}

pub(crate) fn is_reorderable_tab(tab: &DraggableTab) -> bool {
    is_selectable_tab(tab) && tab.reorderable
}

pub(crate) fn is_closeable_tab(tab: &DraggableTab) -> bool {
    is_selectable_tab(tab) && tab.closeable
}

/// Inclusive index range of the contiguous reorderable run containing `index`.
pub(crate) fn reorderable_run(tabs: &[DraggableTab], index: usize) -> Option<(usize, usize)> {
    if !tabs.get(index).is_some_and(is_reorderable_tab) {
        return None;
    }
    let mut start = index;
    while start > 0 && tabs.get(start - 1).is_some_and(is_reorderable_tab) {
        start -= 1;
    }
    let mut end = index;
    while tabs.get(end + 1).is_some_and(is_reorderable_tab) {
        end += 1;
    }
    Some((start, end))
}

fn clamp_reorder_target(
    tabs: &[DraggableTab],
    source_index: usize,
    candidate: usize,
) -> Option<usize> {
    let (run_start, run_end) = reorderable_run(tabs, source_index)?;
    Some(candidate.clamp(run_start, run_end))
}

#[cfg(test)]
pub(crate) fn reorder_target_at_col_with_options(
    tabs: &[DraggableTab],
    opts: &TabDisplayOptions<'_>,
    col: usize,
    source_index: usize,
) -> Option<usize> {
    let candidate = DraggableTabBar::reorder_index_at_col_with_options(tabs, opts, col)?;
    clamp_reorder_target(tabs, source_index, candidate)
}

pub(crate) fn reorder_target_at_view_col_with_options(
    tabs: &[DraggableTab],
    opts: &TabDisplayOptions<'_>,
    vp: &TabViewportOptions,
    col: usize,
    source_index: usize,
) -> Option<usize> {
    let candidate =
        DraggableTabBar::reorder_index_at_view_col(tabs, opts, vp, col).unwrap_or_else(|| {
            if col == 0 {
                0
            } else {
                tabs.len().saturating_sub(1)
            }
        });
    clamp_reorder_target(tabs, source_index, candidate)
}

/// Insertion index for a tab transferred onto this bar.
///
/// Non-reorderable selectable tabs are barriers. A pointer on a leading fixed
/// tab resolves to the first slot after that tab, so an incoming tab cannot
/// land before Home. Body drops still append after the last reorderable tab,
/// or after a leading fixed run when the bar has no reorderable tab.
pub(crate) fn transfer_insertion_index(
    tabs: &[DraggableTab],
    opts: &TabDisplayOptions<'_>,
    vp: &TabViewportOptions,
    view_col: usize,
    over_body: bool,
) -> usize {
    if over_body {
        return body_transfer_insertion_index(tabs);
    }
    let raw = DraggableTabBar::reorder_index_at_view_col(tabs, opts, vp, view_col)
        .unwrap_or_else(|| tabs.len().saturating_sub(1));
    clamp_transfer_insertion(tabs, raw)
}

fn body_transfer_insertion_index(tabs: &[DraggableTab]) -> usize {
    if let Some(index) = tabs.iter().rposition(is_reorderable_tab) {
        return index.saturating_add(1);
    }
    tabs.iter()
        .position(|tab| !is_selectable_tab(tab))
        .unwrap_or(tabs.len())
}

fn clamp_transfer_insertion(tabs: &[DraggableTab], candidate: usize) -> usize {
    let Some(tab) = tabs.get(candidate) else {
        return candidate.min(tabs.len());
    };
    let leading_fixed = is_selectable_tab(tab)
        && !tab.reorderable
        && !tabs[..candidate].iter().any(is_reorderable_tab);
    if leading_fixed {
        candidate.saturating_add(1)
    } else {
        candidate
    }
}

fn separator_width(variant: DraggableTabBarVariant, divider: char) -> usize {
    match variant {
        DraggableTabBarVariant::Bordered => UnicodeWidthChar::width(divider).unwrap_or(1),
        DraggableTabBarVariant::FrameLine => 0,
    }
}

#[cfg(test)]
pub(crate) fn tab_metrics(
    tab: &DraggableTab,
    variant: DraggableTabBarVariant,
    accent_symbol: char,
    close_symbol: &str,
    show_close_buttons: bool,
) -> TabMetrics {
    tab_metrics_with_options(
        tab,
        &TabDisplayOptions {
            variant,
            divider: '|',
            accent_symbol,
            close_symbol,
            show_close_buttons,
            tab_max_width: None,
            overflow: DraggableTabBarOverflow::Scroll,
            show_file_icons: false,
            file_icon_style: FileIconStyle::NerdFont,
            file_icon_palette: &FileIconPalette::default(),
            file_icon_overrides: &HashMap::new(),
            width_lock: None,
        },
    )
}

pub(crate) fn tab_metrics_with_options(
    tab: &DraggableTab,
    opts: &TabDisplayOptions<'_>,
) -> TabMetrics {
    let label_w = tab_label_width(tab, opts);
    tab_metrics_with_label_width(tab, opts, label_w)
}

fn tab_label_width(tab: &DraggableTab, opts: &TabDisplayOptions<'_>) -> usize {
    let mut label_w = UnicodeWidthStr::width(tab.label.as_ref());
    if let Some(max) = opts.tab_max_width {
        let max = (max as usize).max(1);
        label_w = label_w.min(max);
    }
    label_w
}

fn tab_metrics_with_label_width(
    tab: &DraggableTab,
    opts: &TabDisplayOptions<'_>,
    label_w: usize,
) -> TabMetrics {
    let icon_w = resolve_tab_icon(
        tab,
        opts.show_file_icons,
        opts.file_icon_style,
        opts.file_icon_palette,
        opts.file_icon_overrides,
    )
    .map(|icon| UnicodeWidthStr::width(icon.content.as_ref()).saturating_add(1))
    .unwrap_or(0);

    let badge_w = tab
        .right_badge
        .as_ref()
        .map(|badge| UnicodeWidthStr::width(badge.content.as_ref()))
        .unwrap_or(0);
    let badge_gap_w = if badge_w > 0 { 1 } else { 0 };

    let close_symbol_w = UnicodeWidthStr::width(opts.close_symbol).max(1);
    let has_close = opts.show_close_buttons && is_closeable_tab(tab);
    let close_gap_w = if has_close { 1 } else { 0 };
    let close_zone_w = if has_close { close_symbol_w } else { 0 };

    match opts.variant {
        DraggableTabBarVariant::Bordered => {
            let close_start =
                has_close.then_some(1 + icon_w + label_w + badge_gap_w + badge_w + close_gap_w);
            let close_end = has_close.then_some(
                1 + icon_w + label_w + badge_gap_w + badge_w + close_gap_w + close_zone_w,
            );
            TabMetrics {
                width: 1
                    + icon_w
                    + label_w
                    + badge_gap_w
                    + badge_w
                    + close_gap_w
                    + close_zone_w
                    + 1,
                close_start,
                close_end,
                label_width: label_w,
            }
        }
        DraggableTabBarVariant::FrameLine => {
            let accent_w = UnicodeWidthChar::width(opts.accent_symbol).unwrap_or(1);
            let close_start = has_close
                .then_some(accent_w + 1 + icon_w + label_w + badge_gap_w + badge_w + close_gap_w);
            let close_end = has_close.then_some(
                accent_w
                    + 1
                    + icon_w
                    + label_w
                    + badge_gap_w
                    + badge_w
                    + close_gap_w
                    + close_zone_w,
            );
            TabMetrics {
                width: accent_w
                    + 1
                    + icon_w
                    + label_w
                    + badge_gap_w
                    + badge_w
                    + close_gap_w
                    + close_zone_w
                    + 1,
                close_start,
                close_end,
                label_width: label_w,
            }
        }
    }
}

fn natural_tab_metrics(tabs: &[DraggableTab], opts: &TabDisplayOptions<'_>) -> Vec<TabMetrics> {
    tabs.iter()
        .map(|tab| tab_metrics_with_options(tab, opts))
        .collect()
}

fn tab_metrics_for_viewport(
    tabs: &[DraggableTab],
    opts: &TabDisplayOptions<'_>,
    viewport_width: Option<usize>,
) -> Vec<TabMetrics> {
    let natural = natural_tab_metrics(tabs, opts);
    let Some(viewport_width) = viewport_width else {
        return apply_tab_width_lock(tabs, opts, natural);
    };

    let DraggableTabBarOverflow::ShrinkThenScroll { min_tab_width } = opts.overflow else {
        return apply_tab_width_lock(tabs, opts, natural);
    };

    if tabs.is_empty() || viewport_width == 0 {
        return apply_tab_width_lock(tabs, opts, natural);
    }

    let natural_total = total_width_for_metrics(&natural, opts);
    if natural_total <= viewport_width {
        return apply_tab_width_lock(tabs, opts, natural);
    }

    let min_tab_width = (min_tab_width as usize).max(1);
    let min_label_widths = natural
        .iter()
        .map(|metrics| {
            let fixed_width = metrics.width.saturating_sub(metrics.label_width);
            metrics
                .label_width
                .min(min_tab_width.saturating_sub(fixed_width))
        })
        .collect::<Vec<_>>();
    let fixed_total = natural
        .iter()
        .map(|metrics| metrics.width.saturating_sub(metrics.label_width))
        .sum::<usize>()
        .saturating_add(separator_width(opts.variant, opts.divider) * tabs.len().saturating_sub(1));
    let min_total = fixed_total.saturating_add(min_label_widths.iter().sum::<usize>());

    if min_total >= natural_total {
        return apply_tab_width_lock(tabs, opts, natural);
    }

    if min_total > viewport_width {
        let metrics = tabs
            .iter()
            .zip(min_label_widths)
            .map(|(tab, label_width)| tab_metrics_with_label_width(tab, opts, label_width))
            .collect();
        return apply_tab_width_lock(tabs, opts, metrics);
    }

    let max_label_width = natural
        .iter()
        .map(|metrics| metrics.label_width)
        .max()
        .unwrap_or(0);
    let mut low = 0usize;
    let mut high = max_label_width;
    while low < high {
        let mid = (low + high).div_ceil(2);
        let total = total_width_for_label_cap(&natural, &min_label_widths, fixed_total, mid);
        if total <= viewport_width {
            low = mid;
        } else {
            high = mid.saturating_sub(1);
        }
    }

    let cap = low;
    let mut label_widths = natural
        .iter()
        .zip(&min_label_widths)
        .map(|(metrics, &min_label_width)| metrics.label_width.min(cap.max(min_label_width)))
        .collect::<Vec<_>>();
    let total = fixed_total.saturating_add(label_widths.iter().sum::<usize>());
    let mut spare = viewport_width.saturating_sub(total);
    if spare > 0 {
        for (label_width, natural_metrics) in label_widths.iter_mut().zip(&natural) {
            if spare == 0 {
                break;
            }
            if *label_width < natural_metrics.label_width {
                *label_width += 1;
                spare -= 1;
            }
        }
    }

    let metrics = tabs
        .iter()
        .zip(label_widths)
        .map(|(tab, label_width)| tab_metrics_with_label_width(tab, opts, label_width))
        .collect();
    apply_tab_width_lock(tabs, opts, metrics)
}

fn apply_tab_width_lock(
    tabs: &[DraggableTab],
    opts: &TabDisplayOptions<'_>,
    mut metrics: Vec<TabMetrics>,
) -> Vec<TabMetrics> {
    let Some(lock) = opts.width_lock else {
        return metrics;
    };
    let (Some(tab), Some(current)) = (tabs.get(lock.index), metrics.get(lock.index)) else {
        return metrics;
    };
    if !is_selectable_tab(tab) {
        return metrics;
    }
    let fixed_width = current.width.saturating_sub(current.label_width);
    let label_width = lock.width.saturating_sub(fixed_width);
    metrics[lock.index] = tab_metrics_with_label_width(tab, opts, label_width);
    metrics
}

fn total_width_for_label_cap(
    natural: &[TabMetrics],
    min_label_widths: &[usize],
    fixed_total: usize,
    cap: usize,
) -> usize {
    fixed_total.saturating_add(
        natural
            .iter()
            .zip(min_label_widths)
            .map(|(metrics, &min_label_width)| metrics.label_width.min(cap.max(min_label_width)))
            .sum::<usize>(),
    )
}

fn total_width_for_metrics(metrics: &[TabMetrics], opts: &TabDisplayOptions<'_>) -> usize {
    let tabs_width = metrics.iter().map(|metrics| metrics.width).sum::<usize>();
    tabs_width.saturating_add(
        separator_width(opts.variant, opts.divider) * metrics.len().saturating_sub(1),
    )
}

fn tab_runs_for_metrics(
    metrics: &[TabMetrics],
    opts: &TabDisplayOptions<'_>,
) -> (Vec<(usize, usize, TabMetrics)>, usize) {
    let mut runs = Vec::with_capacity(metrics.len());
    let mut total_width = 0usize;
    for (i, tab_metrics) in metrics.iter().copied().enumerate() {
        let start = total_width;
        let end = start.saturating_add(tab_metrics.width);
        runs.push((start, end, tab_metrics));
        total_width = end;
        if i + 1 < metrics.len() {
            total_width = total_width.saturating_add(separator_width(opts.variant, opts.divider));
        }
    }
    (runs, total_width)
}

fn tab_runs_for_viewport(
    tabs: &[DraggableTab],
    opts: &TabDisplayOptions<'_>,
    viewport_width: Option<usize>,
) -> (Vec<(usize, usize, TabMetrics)>, usize) {
    let metrics = tab_metrics_for_viewport(tabs, opts, viewport_width);
    tab_runs_for_metrics(&metrics, opts)
}

fn tabs_prefix_width_from_metrics(
    metrics: &[TabMetrics],
    opts: &TabDisplayOptions<'_>,
    offset: usize,
) -> usize {
    let upto = offset.min(metrics.len());
    let tabs_width = metrics
        .iter()
        .take(upto)
        .map(|metrics| metrics.width)
        .sum::<usize>();
    let separators = upto.min(metrics.len().saturating_sub(1));
    tabs_width.saturating_add(separator_width(opts.variant, opts.divider) * separators)
}

#[cfg(test)]
fn tabs_prefix_width(tabs: &[DraggableTab], opts: &TabDisplayOptions<'_>, offset: usize) -> usize {
    let metrics = tab_metrics_for_viewport(tabs, opts, None);
    tabs_prefix_width_from_metrics(&metrics, opts, offset)
}

fn default_overflow_control_label(side: OverflowControlSide, hidden_count: usize) -> Arc<str> {
    match side {
        OverflowControlSide::Left => Arc::from(format!(" {} ", hidden_count)),
        OverflowControlSide::Right => Arc::from(format!("  {}", hidden_count)),
    }
}

fn lookup_icon_override<'a>(
    key: &str,
    overrides: &'a HashMap<Arc<str>, FileIconOverride>,
) -> Option<&'a FileIconOverride> {
    let path = Path::new(key);
    if let Some(name) = path.file_name().and_then(|n| n.to_str())
        && let Some(override_icon) = overrides.get(name)
    {
        return Some(override_icon);
    }
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        return overrides.get(ext);
    }
    None
}

pub(crate) fn resolve_tab_icon(
    tab: &DraggableTab,
    show_file_icons: bool,
    file_icon_style: FileIconStyle,
    file_icon_palette: &FileIconPalette,
    file_icon_overrides: &HashMap<Arc<str>, FileIconOverride>,
) -> Option<Span> {
    if let Some(leading) = &tab.leading {
        return Some(leading.to_span());
    }

    if let Some(icon) = &tab.icon {
        return Some(icon.clone());
    }

    if !show_file_icons {
        return None;
    }

    let key = tab.path.as_deref().unwrap_or(tab.label.as_ref());
    if let Some(override_icon) = lookup_icon_override(key, file_icon_overrides) {
        let mut span = Span::new(override_icon.icon.clone());
        if let Some(color) = override_icon.color {
            span = span.fg(color);
        }
        return Some(span);
    }

    match file_icon_style {
        FileIconStyle::Text => Some(Span::new("[F]")),
        FileIconStyle::NerdFont | FileIconStyle::NerdFontColored => {
            let (icon, color) = file_icon(key, file_icon_palette);
            let mut span = Span::new(icon);
            if matches!(file_icon_style, FileIconStyle::NerdFontColored)
                && let Some(color) = color
            {
                span = span.fg(color);
            }
            Some(span)
        }
    }
}

impl From<DraggableTabBar> for Element {
    fn from(mut value: DraggableTabBar) -> Self {
        let ids = ItemIds::new(value.tabs.iter().map(|tab| tab.id.as_ref()));
        value.selected = value
            .selection
            .resolve(value.selected, &ids, value.tabs.len());
        if value.selection.by_id.is_some()
            && value
                .tabs
                .iter()
                .enumerate()
                .any(|(i, tab)| tab.kind == DraggableTabKind::Tab && ids.get(i).is_none())
        {
            for (i, tab) in Arc::make_mut(&mut value.tabs).iter_mut().enumerate() {
                if tab.kind == DraggableTabKind::Tab && ids.get(i).is_none() {
                    tab.disabled = true;
                }
            }
        }
        value.selected = value
            .selected
            .filter(|&i| value.tabs[i].kind == DraggableTabKind::Tab);
        value.transfer_select = value.on_select.clone();
        value
            .selection
            .bind_context_menu(&mut value.on_context_menu, &ids);
        value.on_select = with_identity(
            value.on_select,
            value.selection.callback.clone(),
            ids.clone(),
            |event| event.index,
            |event, id| TabIdEvent {
                index: event.index,
                id,
            },
        );

        value.on_action = with_identity(
            value.on_action,
            value.on_action_id.take(),
            ids.clone(),
            |event| event.index,
            |event, id| TabIdEvent {
                index: event.index,
                id,
            },
        );
        value.on_close = with_identity(
            value.on_close,
            value.on_close_id.take(),
            ids.clone(),
            |event| event.index,
            |event, id| TabIdEvent {
                index: event.index,
                id,
            },
        );
        value.on_reorder = with_identity(
            value.on_reorder,
            value.on_reorder_id.take(),
            ids.clone(),
            |event| event.from,
            |event, id| DraggableTabReorderIdEvent {
                reorder: *event,
                id,
            },
        );
        value.on_transfer = with_identity(
            value.on_transfer,
            value.on_transfer_id.take(),
            ids,
            |event| event.from,
            |event, id| DraggableTabTransferIdEvent {
                transfer: event.clone(),
                id,
            },
        );
        // Formatted once the builder is complete, so every later consumer - measurement, layout,
        // hit-testing, and rendering - reads the same drawn text.
        if let Some(format) = value.position_label.clone() {
            value.tabs = value
                .tabs
                .iter()
                .enumerate()
                .map(|(position, tab)| {
                    let base = tab.base_label.clone().unwrap_or_else(|| tab.label.clone());
                    let mut tab = tab.clone();
                    tab.label = format(position, &base);
                    tab.base_label = Some(base);
                    tab
                })
                .collect();
        }
        Element::new(ElementKind::DraggableTabBar(Box::new(value)))
    }
}

impl crate::layout::hash::LayoutHash for DraggableTabBar {
    fn layout_hash(
        &self,
        hasher: &mut impl std::hash::Hasher,
        _recurse: &dyn Fn(&crate::core::element::Element) -> Option<u64>,
    ) -> Option<()> {
        use std::hash::Hash;
        self.width.hash(hasher);
        self.height.hash(hasher);
        self.border.hash(hasher);
        self.border_style.hash(hasher);
        self.padding.hash(hasher);
        self.tabs.len().hash(hasher);
        // Auto-sized strips must invalidate measurement when tab content changes.
        let options = self.display_options();
        for tab in self.tabs.iter() {
            tab_metrics_with_options(tab, &options).width.hash(hasher);
            tab.effects.hash(hasher);
        }
        self.selected.hash(hasher);
        self.divider.hash(hasher);
        self.close_symbol.hash(hasher);
        self.accent_symbol.hash(hasher);
        self.active_accent_symbol.hash(hasher);
        self.close_on_hover_only.hash(hasher);
        self.label_presentation.hash(hasher);
        self.tab_max_width.hash(hasher);
        self.overflow.hash(hasher);
        self.show_overflow_controls.hash(hasher);
        self.overflow_labels.left.is_some().hash(hasher);
        self.overflow_labels.right.is_some().hash(hasher);
        self.position_label.is_some().hash(hasher);
        self.empty_text.hash(hasher);
        self.scroll_offset.hash(hasher);
        self.show_file_icons.hash(hasher);
        self.file_icon_style.hash(hasher);
        self.variant.hash(hasher);
        self.show_close_buttons.hash(hasher);
        self.draggable.hash(hasher);
        self.drag_preview.hash(hasher);
        self.reorder_mode.hash(hasher);
        self.drag_threshold.hash(hasher);
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use crate::style::{FileIconPalette, Span, Style};

    use super::{
        DraggableTab, DraggableTabBar, DraggableTabBarOverflow, DraggableTabBarVariant,
        DraggableTabHitPart,
    };
    use crate::widgets::{CapStyle, FileIconStyle};

    #[test]
    fn hit_at_col_detects_close_region() {
        let tabs = vec![DraggableTab::new("main.rs").closeable(true)];
        let label_w = "main.rs".chars().count();
        let hit = DraggableTabBar::hit_at_col(
            &tabs,
            DraggableTabBarVariant::Bordered,
            '|',
            '|',
            "x",
            true,
            1 + label_w + 1,
        )
        .expect("expected hit");
        assert_eq!(hit.index, 0);
        assert_eq!(hit.part, DraggableTabHitPart::Close);
    }

    #[test]
    fn hit_at_col_detects_close_region_with_badge() {
        let tab = DraggableTab::new("main.rs")
            .right_badge(Span::new("M"))
            .closeable(true);
        let tabs = vec![tab];
        let metrics =
            super::tab_metrics(&tabs[0], DraggableTabBarVariant::Bordered, '|', "x", true);
        let close_col = metrics.close_start.expect("close start");
        let hit = DraggableTabBar::hit_at_col(
            &tabs,
            DraggableTabBarVariant::Bordered,
            '|',
            '|',
            "x",
            true,
            close_col,
        )
        .expect("expected hit");
        assert_eq!(hit.index, 0);
        assert_eq!(hit.part, DraggableTabHitPart::Close);
    }

    #[test]
    fn action_tab_does_not_reserve_close_region() {
        let tab = DraggableTab::action("+").closeable(true);
        let metrics = super::tab_metrics(&tab, DraggableTabBarVariant::Bordered, '|', "x", true);

        assert_eq!(metrics.close_start, None);
        assert_eq!(metrics.close_end, None);
        assert_eq!(metrics.width, 3);
    }

    #[test]
    fn hit_at_col_returns_none_on_separator() {
        let tabs = vec![DraggableTab::new("a"), DraggableTab::new("b")];
        let separator_col = 3; // first tab " a " is width 3
        let hit = DraggableTabBar::hit_at_col(
            &tabs,
            DraggableTabBarVariant::Bordered,
            '|',
            '|',
            "x",
            true,
            separator_col,
        );
        assert!(hit.is_none());
    }

    #[test]
    fn frame_line_content_width_is_nonzero() {
        let tabs = vec![DraggableTab::new("file.rs").closeable(true)];
        let width = DraggableTabBar::content_width(
            &tabs,
            DraggableTabBarVariant::FrameLine,
            '|',
            '|',
            "x",
            true,
        );
        assert!(width > 0);
    }

    #[test]
    fn reorder_index_maps_separator_to_adjacent_tab() {
        let tabs = vec![DraggableTab::new("a"), DraggableTab::new("b")];
        let separator_col = 3; // first tab " a " is width 3
        let idx = DraggableTabBar::reorder_index_at_col(
            &tabs,
            DraggableTabBarVariant::Bordered,
            '|',
            '|',
            "x",
            true,
            separator_col,
        )
        .expect("expected mapped index");
        assert_eq!(idx, 1);
    }

    #[test]
    fn adjacent_reorder_waits_until_midpoint_for_wider_neighbor() {
        let tabs = vec![DraggableTab::new("a"), DraggableTab::new("very-long-name")];
        let at_divider = 3; // after " a " in bordered variant

        let opts = super::TabDisplayOptions {
            variant: DraggableTabBarVariant::Bordered,
            divider: '|',
            accent_symbol: '|',
            close_symbol: "x",
            show_close_buttons: false,
            tab_max_width: None,
            overflow: super::DraggableTabBarOverflow::Scroll,
            show_file_icons: false,
            file_icon_style: FileIconStyle::NerdFont,
            file_icon_palette: &FileIconPalette::default(),
            file_icon_overrides: &HashMap::new(),
            width_lock: None,
        };
        let target = DraggableTabBar::adjacent_reorder_target(&tabs, &opts, 0, at_divider);
        assert!(target.is_none());

        let second_start =
            super::tab_metrics(&tabs[0], DraggableTabBarVariant::Bordered, '|', "x", false).width
                + super::separator_width(DraggableTabBarVariant::Bordered, '|');
        let second_mid = second_start
            + super::tab_metrics(&tabs[1], DraggableTabBarVariant::Bordered, '|', "x", false).width
                / 2;
        let target = DraggableTabBar::adjacent_reorder_target(&tabs, &opts, 0, second_mid);
        assert_eq!(target, Some(1));
    }

    #[test]
    fn adjacent_reorder_does_not_target_trailing_action_tab() {
        let tabs = vec![
            DraggableTab::new("a"),
            DraggableTab::new("b"),
            DraggableTab::action("+"),
        ];
        let opts = super::TabDisplayOptions {
            variant: DraggableTabBarVariant::Bordered,
            divider: '|',
            accent_symbol: '|',
            close_symbol: "x",
            show_close_buttons: false,
            tab_max_width: None,
            overflow: super::DraggableTabBarOverflow::Scroll,
            show_file_icons: false,
            file_icon_style: FileIconStyle::NerdFont,
            file_icon_palette: &FileIconPalette::default(),
            file_icon_overrides: &HashMap::new(),
            width_lock: None,
        };
        let action_mid = super::tabs_prefix_width(&tabs, &opts, 2)
            + super::tab_metrics(&tabs[2], DraggableTabBarVariant::Bordered, '|', "x", false).width
                / 2;

        let target = DraggableTabBar::adjacent_reorder_target(&tabs, &opts, 1, action_mid);

        assert_eq!(target, None);
    }

    #[test]
    fn tab_prefix_includes_the_separator_before_the_target() {
        let tabs = vec![DraggableTab::new("alpha"), DraggableTab::new("beta")];
        let overrides = HashMap::new();
        let opts = super::TabDisplayOptions {
            variant: DraggableTabBarVariant::Bordered,
            divider: '|',
            accent_symbol: '|',
            close_symbol: "x",
            show_close_buttons: false,
            tab_max_width: None,
            overflow: super::DraggableTabBarOverflow::Scroll,
            show_file_icons: false,
            file_icon_style: FileIconStyle::NerdFont,
            file_icon_palette: &FileIconPalette::default(),
            file_icon_overrides: &overrides,
            width_lock: None,
        };
        let first =
            super::tab_metrics(&tabs[0], DraggableTabBarVariant::Bordered, '|', "x", false).width;

        assert_eq!(
            super::tabs_prefix_width(&tabs, &opts, 1),
            first + super::separator_width(DraggableTabBarVariant::Bordered, '|')
        );
    }

    #[test]
    fn on_drop_reorder_maps_action_hit_to_previous_tab() {
        let tabs = vec![
            DraggableTab::new("a"),
            DraggableTab::new("b"),
            DraggableTab::action("+"),
        ];
        let opts = super::TabDisplayOptions {
            variant: DraggableTabBarVariant::Bordered,
            divider: '|',
            accent_symbol: '|',
            close_symbol: "x",
            show_close_buttons: false,
            tab_max_width: None,
            overflow: super::DraggableTabBarOverflow::Scroll,
            show_file_icons: false,
            file_icon_style: FileIconStyle::NerdFont,
            file_icon_palette: &FileIconPalette::default(),
            file_icon_overrides: &HashMap::new(),
            width_lock: None,
        };
        let action_col = super::tabs_prefix_width(&tabs, &opts, 2);

        let raw_target =
            DraggableTabBar::reorder_index_at_col_with_options(&tabs, &opts, action_col);
        let reorder_target = super::reorder_target_at_col_with_options(&tabs, &opts, action_col, 1);

        assert_eq!(raw_target, Some(2));
        assert_eq!(reorder_target, Some(1));
    }

    #[test]
    fn viewport_layout_keeps_partially_visible_tab() {
        let tabs = vec![
            DraggableTab::new("alpha"),
            DraggableTab::new("beta-gamma"),
            DraggableTab::new("delta"),
        ];
        let first =
            super::tab_metrics(&tabs[0], DraggableTabBarVariant::Bordered, '|', "x", false).width;
        let sep = super::separator_width(DraggableTabBarVariant::Bordered, '|');
        let second =
            super::tab_metrics(&tabs[1], DraggableTabBarVariant::Bordered, '|', "x", false).width;
        let viewport_width = first + sep + (second / 2).max(1);

        let overrides: HashMap<std::sync::Arc<str>, super::FileIconOverride> = HashMap::new();
        let layout = DraggableTabBar::viewport_layout(
            &tabs,
            &super::TabDisplayOptions {
                variant: DraggableTabBarVariant::Bordered,
                divider: '|',
                accent_symbol: '|',
                close_symbol: "x",
                show_close_buttons: false,
                tab_max_width: None,
                overflow: super::DraggableTabBarOverflow::Scroll,
                show_file_icons: false,
                file_icon_style: crate::widgets::FileIconStyle::NerdFont,
                file_icon_palette: &FileIconPalette::default(),
                file_icon_overrides: &overrides,
                width_lock: None,
            },
            &super::TabViewportOptions {
                scroll_offset: 0,
                viewport_width,
                show_overflow_controls: true,
                overflow_labels: Default::default(),
            },
        );

        assert_eq!(layout.visible_tabs.len(), 2);
        assert_eq!(layout.visible_tabs[0].index, 0);
        assert_eq!(layout.visible_tabs[1].index, 1);
        assert!(
            layout.visible_tabs[1]
                .end
                .saturating_sub(layout.visible_tabs[1].start)
                < second
        );
        assert_eq!(layout.hidden_right, 2);
    }

    #[test]
    fn viewport_layout_can_clip_left_tab() {
        let tabs = vec![
            DraggableTab::new("alpha"),
            DraggableTab::new("beta"),
            DraggableTab::new("gamma"),
        ];
        let overrides: HashMap<std::sync::Arc<str>, super::FileIconOverride> = HashMap::new();
        let layout = DraggableTabBar::viewport_layout(
            &tabs,
            &super::TabDisplayOptions {
                variant: DraggableTabBarVariant::Bordered,
                divider: '|',
                accent_symbol: '|',
                close_symbol: "x",
                show_close_buttons: false,
                tab_max_width: None,
                overflow: super::DraggableTabBarOverflow::Scroll,
                show_file_icons: false,
                file_icon_style: crate::widgets::FileIconStyle::NerdFont,
                file_icon_palette: &FileIconPalette::default(),
                file_icon_overrides: &overrides,
                width_lock: None,
            },
            &super::TabViewportOptions {
                scroll_offset: 1,
                viewport_width: 10,
                show_overflow_controls: true,
                overflow_labels: Default::default(),
            },
        );

        assert!(layout.hidden_left > 0);
        let first = layout.visible_tabs.first().expect("expected visible tabs");
        assert_eq!(first.index, 0);
        assert!(first.clip_left > 0);
    }

    #[test]
    fn shrink_then_scroll_fits_tabs_before_scrolling() {
        let tabs = vec![
            DraggableTab::new("abcdef"),
            DraggableTab::new("abcdef"),
            DraggableTab::new("abcdef"),
        ];
        let overrides: HashMap<std::sync::Arc<str>, super::FileIconOverride> = HashMap::new();
        let opts = super::TabDisplayOptions {
            variant: DraggableTabBarVariant::Bordered,
            divider: '|',
            accent_symbol: '|',
            close_symbol: "x",
            show_close_buttons: false,
            tab_max_width: None,
            overflow: DraggableTabBarOverflow::ShrinkThenScroll { min_tab_width: 5 },
            show_file_icons: false,
            file_icon_style: crate::widgets::FileIconStyle::NerdFont,
            file_icon_palette: &FileIconPalette::default(),
            file_icon_overrides: &overrides,
            width_lock: None,
        };

        let layout = DraggableTabBar::viewport_layout(
            &tabs,
            &opts,
            &super::TabViewportOptions {
                scroll_offset: 0,
                viewport_width: 20,
                show_overflow_controls: true,
                overflow_labels: Default::default(),
            },
        );

        assert_eq!(layout.hidden_left, 0);
        assert_eq!(layout.hidden_right, 0);
        assert!(layout.left_control.is_none());
        assert!(layout.right_control.is_none());
        assert_eq!(layout.visible_tabs.len(), 3);
        assert_eq!(layout.visible_tabs[0].metrics.label_width, 4);
        assert_eq!(layout.visible_tabs.last().expect("last tab").end, 20);
    }

    #[test]
    fn shrink_then_scroll_scrolls_after_min_widths() {
        let tabs = vec![
            DraggableTab::new("abcdef"),
            DraggableTab::new("abcdef"),
            DraggableTab::new("abcdef"),
        ];
        let overrides: HashMap<std::sync::Arc<str>, super::FileIconOverride> = HashMap::new();
        let opts = super::TabDisplayOptions {
            variant: DraggableTabBarVariant::Bordered,
            divider: '|',
            accent_symbol: '|',
            close_symbol: "x",
            show_close_buttons: false,
            tab_max_width: None,
            overflow: DraggableTabBarOverflow::ShrinkThenScroll { min_tab_width: 5 },
            show_file_icons: false,
            file_icon_style: crate::widgets::FileIconStyle::NerdFont,
            file_icon_palette: &FileIconPalette::default(),
            file_icon_overrides: &overrides,
            width_lock: None,
        };

        let layout = DraggableTabBar::viewport_layout(
            &tabs,
            &opts,
            &super::TabViewportOptions {
                scroll_offset: 0,
                viewport_width: 14,
                show_overflow_controls: true,
                overflow_labels: Default::default(),
            },
        );

        assert_eq!(layout.visible_tabs[0].metrics.width, 5);
        assert_eq!(layout.visible_tabs[0].metrics.label_width, 3);
        assert_eq!(layout.hidden_left, 0);
        assert!(layout.hidden_right > 0);
        assert!(layout.right_control.is_some());
    }

    #[test]
    fn shrink_then_scroll_hit_testing_uses_shrunken_widths() {
        let tabs = vec![
            DraggableTab::new("abcdef"),
            DraggableTab::new("abcdef"),
            DraggableTab::new("abcdef"),
        ];
        let overrides: HashMap<std::sync::Arc<str>, super::FileIconOverride> = HashMap::new();
        let opts = super::TabDisplayOptions {
            variant: DraggableTabBarVariant::Bordered,
            divider: '|',
            accent_symbol: '|',
            close_symbol: "x",
            show_close_buttons: false,
            tab_max_width: None,
            overflow: DraggableTabBarOverflow::ShrinkThenScroll { min_tab_width: 5 },
            show_file_icons: false,
            file_icon_style: crate::widgets::FileIconStyle::NerdFont,
            file_icon_palette: &FileIconPalette::default(),
            file_icon_overrides: &overrides,
            width_lock: None,
        };

        let hit = DraggableTabBar::hit_target_at_view_col(
            &tabs,
            &opts,
            &super::TabViewportOptions {
                scroll_offset: 0,
                viewport_width: 20,
                show_overflow_controls: true,
                overflow_labels: Default::default(),
            },
            7,
        );

        std::assert_matches!(
            hit,
            Some(super::DraggableTabHitTarget::Tab(super::DraggableTabHit {
                index: 1,
                part: DraggableTabHitPart::Body,
            }))
        );
    }

    #[test]
    fn overflow_right_label_has_left_padding() {
        assert_eq!(
            super::OverflowLabels::default()
                .label(super::OverflowControlSide::Right, 1)
                .as_ref(),
            "  1"
        );
    }

    #[test]
    fn custom_overflow_labels_replace_defaults() {
        let labels = super::OverflowLabels {
            left: Some(std::sync::Arc::new(|hidden| {
                std::sync::Arc::from(format!("<{hidden}"))
            })),
            right: None,
        };

        assert_eq!(
            labels.label(super::OverflowControlSide::Left, 3).as_ref(),
            "<3"
        );
        assert_eq!(labels.width(super::OverflowControlSide::Left, 3), 2);
        assert_eq!(
            labels.label(super::OverflowControlSide::Right, 3).as_ref(),
            super::OverflowLabels::default()
                .label(super::OverflowControlSide::Right, 3)
                .as_ref()
        );
    }

    #[test]
    fn custom_overflow_labels_drive_layout_and_hit_testing() {
        let tabs = vec![
            DraggableTab::new("abcdef"),
            DraggableTab::new("abcdef"),
            DraggableTab::new("abcdef"),
        ];
        let overrides: HashMap<std::sync::Arc<str>, super::FileIconOverride> = HashMap::new();
        let opts = super::TabDisplayOptions {
            variant: DraggableTabBarVariant::Bordered,
            divider: '|',
            accent_symbol: '|',
            close_symbol: "x",
            show_close_buttons: false,
            tab_max_width: None,
            overflow: super::DraggableTabBarOverflow::Scroll,
            show_file_icons: false,
            file_icon_style: crate::widgets::FileIconStyle::NerdFont,
            file_icon_palette: &FileIconPalette::default(),
            file_icon_overrides: &overrides,
            width_lock: None,
        };
        // Five columns wide, versus three for the default right label.
        let viewport = super::TabViewportOptions {
            scroll_offset: 0,
            viewport_width: 20,
            show_overflow_controls: true,
            overflow_labels: super::OverflowLabels {
                left: None,
                right: Some(std::sync::Arc::new(|hidden| {
                    std::sync::Arc::from(format!(" +{hidden}> "))
                })),
            },
        };

        let layout = DraggableTabBar::viewport_layout(&tabs, &opts, &viewport);
        let right = layout.right_control.clone().expect("right control");
        assert_eq!(right.label.as_ref(), " +2> ");
        assert_eq!(right.start, 15);
        assert_eq!(right.end, 20);
        assert_eq!(layout.content_width, 15);

        std::assert_matches!(
            DraggableTabBar::hit_target_at_view_col(&tabs, &opts, &viewport, 15),
            Some(super::DraggableTabHitTarget::Overflow(
                super::OverflowControlSide::Right
            ))
        );
        // The wider label pushes the hit target left; the default label would not reach here.
        assert!(!matches!(
            DraggableTabBar::hit_target_at_view_col(&tabs, &opts, &viewport, 14),
            Some(super::DraggableTabHitTarget::Overflow(_))
        ));
    }

    #[test]
    fn overflow_label_builders_feed_the_node() {
        let bar = DraggableTabBar::new()
            .overflow_left_label(|hidden| std::sync::Arc::from(format!("[{hidden}")))
            .overflow_right_label(|hidden| std::sync::Arc::from(format!("{hidden}]")));
        let node: crate::widgets::internal::DraggableTabBarNode = bar.into();
        let viewport = node.viewport_options(20);

        assert_eq!(
            viewport
                .overflow_labels
                .label(super::OverflowControlSide::Left, 4)
                .as_ref(),
            "[4"
        );
        assert_eq!(
            viewport
                .overflow_labels
                .label(super::OverflowControlSide::Right, 4)
                .as_ref(),
            "4]"
        );
    }

    #[test]
    fn empty_text_builders_feed_the_node() {
        let bar = DraggableTabBar::new()
            .empty_text("No open tabs")
            .empty_text_style(Style::default().dim());
        let node: crate::widgets::internal::DraggableTabBarNode = bar.into();

        assert_eq!(node.empty_text.as_deref(), Some("No open tabs"));
        assert_eq!(node.empty_text_style, Style::default().dim());
    }

    #[test]
    fn caps_builders_feed_the_node() {
        let bar = DraggableTabBar::new()
            .caps(CapStyle::Round.chars())
            .tab(DraggableTab::new("A").capped(true));
        let node: crate::widgets::internal::DraggableTabBarNode = bar.into();

        assert_eq!(node.caps, CapStyle::Round.chars());
        assert!(node.tabs[0].capped);
    }

    #[test]
    fn stepping_right_reaches_visible_right_edge() {
        let tabs = vec![
            DraggableTab::new("alpha.rs"),
            DraggableTab::new("beta-long-file-name.rs"),
            DraggableTab::new("gamma.rs"),
            DraggableTab::new("delta.rs"),
            DraggableTab::new("epsilon.rs"),
        ];
        let overrides: HashMap<std::sync::Arc<str>, super::FileIconOverride> = HashMap::new();
        let mut offset = 0usize;
        let viewport_width = 24usize;
        let disp_opts = super::TabDisplayOptions {
            variant: DraggableTabBarVariant::Bordered,
            divider: '|',
            accent_symbol: '|',
            close_symbol: "x",
            show_close_buttons: false,
            tab_max_width: None,
            overflow: super::DraggableTabBarOverflow::Scroll,
            show_file_icons: false,
            file_icon_style: crate::widgets::FileIconStyle::NerdFont,
            file_icon_palette: &FileIconPalette::default(),
            file_icon_overrides: &overrides,
            width_lock: None,
        };

        for _ in 0..64 {
            let next = DraggableTabBar::scroll_offset_for_step(
                &tabs,
                &disp_opts,
                &super::TabViewportOptions {
                    scroll_offset: offset,
                    viewport_width,
                    show_overflow_controls: true,
                    overflow_labels: Default::default(),
                },
                true,
                super::TAB_SCROLL_STEP_CHARS,
            );
            if next == offset {
                break;
            }
            offset = next;
        }

        let layout = DraggableTabBar::viewport_layout(
            &tabs,
            &disp_opts,
            &super::TabViewportOptions {
                scroll_offset: offset,
                viewport_width,
                show_overflow_controls: true,
                overflow_labels: Default::default(),
            },
        );

        assert_eq!(
            layout.hidden_right, 0,
            "offset={} content_width={} hidden_left={} layout={:?}",
            layout.offset, layout.content_width, layout.hidden_left, layout
        );
    }

    fn bordered_opts<'a>(
        palette: &'a FileIconPalette,
        overrides: &'a HashMap<std::sync::Arc<str>, super::FileIconOverride>,
    ) -> super::TabDisplayOptions<'a> {
        super::TabDisplayOptions {
            variant: DraggableTabBarVariant::Bordered,
            divider: '|',
            accent_symbol: '|',
            close_symbol: "x",
            show_close_buttons: false,
            tab_max_width: None,
            overflow: super::DraggableTabBarOverflow::Scroll,
            show_file_icons: false,
            file_icon_style: FileIconStyle::NerdFont,
            file_icon_palette: palette,
            file_icon_overrides: overrides,
            width_lock: None,
        }
    }

    fn wide_viewport() -> super::TabViewportOptions {
        super::TabViewportOptions {
            scroll_offset: 0,
            viewport_width: 200,
            show_overflow_controls: false,
            overflow_labels: Default::default(),
        }
    }

    fn midpoint_col(
        tabs: &[DraggableTab],
        opts: &super::TabDisplayOptions<'_>,
        index: usize,
    ) -> usize {
        super::tabs_prefix_width(tabs, opts, index)
            + super::tab_metrics_with_options(&tabs[index], opts).width / 2
    }

    #[test]
    fn fixed_tab_stays_selectable_and_closeable() {
        let fixed = DraggableTab::new("Home").reorderable(false).closeable(true);
        let action = DraggableTab::action("+").reorderable(true).closeable(true);

        assert!(super::is_selectable_tab(&fixed));
        assert!(!super::is_reorderable_tab(&fixed));
        assert!(super::is_closeable_tab(&fixed));
        assert!(!super::is_selectable_tab(&action));
        assert!(!super::is_reorderable_tab(&action));
        assert!(!super::is_closeable_tab(&action));

        let metrics = super::tab_metrics(&fixed, DraggableTabBarVariant::Bordered, '|', "x", true);
        assert!(metrics.close_start.is_some());
    }

    #[test]
    fn fixed_home_splits_one_reorder_run_for_live_and_on_drop() {
        let tabs = vec![
            DraggableTab::new("Home").reorderable(false),
            DraggableTab::new("Alpha"),
            DraggableTab::new("Beta"),
        ];
        let palette = FileIconPalette::default();
        let overrides = HashMap::new();
        let opts = bordered_opts(&palette, &overrides);
        let home = midpoint_col(&tabs, &opts, 0);
        let alpha = midpoint_col(&tabs, &opts, 1);
        // Live moves left only once the pointer is strictly before the neighbor midpoint.
        let before_alpha = alpha.saturating_sub(1);
        let beta = midpoint_col(&tabs, &opts, 2);

        assert_eq!(
            DraggableTabBar::adjacent_reorder_target(&tabs, &opts, 1, home),
            None
        );
        assert_eq!(
            DraggableTabBar::adjacent_reorder_target(&tabs, &opts, 1, beta),
            Some(2)
        );
        assert_eq!(
            DraggableTabBar::adjacent_reorder_target(&tabs, &opts, 2, before_alpha),
            Some(1)
        );

        assert_eq!(
            super::reorder_target_at_col_with_options(&tabs, &opts, home, 1),
            Some(1)
        );
        assert_eq!(
            super::reorder_target_at_col_with_options(&tabs, &opts, beta, 1),
            Some(2)
        );
        assert_eq!(
            super::reorder_target_at_col_with_options(&tabs, &opts, home, 2),
            Some(1)
        );
    }

    #[test]
    fn interior_fixed_tab_separates_reorder_runs() {
        let tabs = vec![
            DraggableTab::new("Left"),
            DraggableTab::new("Pin").reorderable(false),
            DraggableTab::new("Right"),
        ];
        let palette = FileIconPalette::default();
        let overrides = HashMap::new();
        let opts = bordered_opts(&palette, &overrides);
        let left = midpoint_col(&tabs, &opts, 0);
        let right = midpoint_col(&tabs, &opts, 2);

        assert_eq!(
            DraggableTabBar::adjacent_reorder_target(&tabs, &opts, 0, right),
            None
        );
        assert_eq!(
            DraggableTabBar::adjacent_reorder_target(&tabs, &opts, 2, left),
            None
        );
        assert_eq!(
            super::reorder_target_at_col_with_options(&tabs, &opts, right, 0),
            Some(0)
        );
        assert_eq!(
            super::reorder_target_at_col_with_options(&tabs, &opts, left, 2),
            Some(2)
        );
    }

    #[test]
    fn transfer_cannot_insert_before_a_leading_fixed_tab() {
        let home = vec![DraggableTab::new("Home").reorderable(false)];
        let strip = vec![
            DraggableTab::new("Home").reorderable(false),
            DraggableTab::new("Alpha"),
            DraggableTab::new("Beta"),
            DraggableTab::action("+"),
        ];
        let palette = FileIconPalette::default();
        let overrides = HashMap::new();
        let opts = bordered_opts(&palette, &overrides);
        let viewport = wide_viewport();
        let on_home = midpoint_col(&strip, &opts, 0);
        let on_beta = midpoint_col(&strip, &opts, 2);
        let on_action = midpoint_col(&strip, &opts, 3);

        assert_eq!(
            super::transfer_insertion_index(&home, &opts, &viewport, 0, true),
            1
        );
        assert_eq!(
            super::transfer_insertion_index(&strip, &opts, &viewport, on_home, false),
            1
        );
        assert_eq!(
            super::transfer_insertion_index(&strip, &opts, &viewport, on_beta, false),
            2
        );
        assert_eq!(
            super::transfer_insertion_index(&strip, &opts, &viewport, on_action, false),
            3
        );
        assert_eq!(
            super::transfer_insertion_index(&strip, &opts, &viewport, 0, true),
            3
        );

        let split = vec![
            DraggableTab::new("Left"),
            DraggableTab::new("Pin").reorderable(false),
            DraggableTab::new("Right"),
        ];
        let on_pin = midpoint_col(&split, &opts, 1);
        let on_right = midpoint_col(&split, &opts, 2);
        assert_eq!(
            super::transfer_insertion_index(&split, &opts, &viewport, on_pin, false),
            1,
            "an interior fixed tab accepts the incoming tab at the end of the previous run"
        );
        assert_eq!(
            super::transfer_insertion_index(&split, &opts, &viewport, on_right, false),
            2,
            "the run after an interior fixed tab stays a valid insertion point"
        );
    }
}
