use std::any::Any;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use rustc_hash::FxHashMap;
use smallvec::SmallVec;

use crate::callback::ScopeId;
use crate::core::memo::MemoElement;
use crate::layout::diagram::Diagram;
use crate::overlay::Portal;
use crate::style::{LayoutConstraints, Length, ShrinkPriority, Theme};
#[cfg(feature = "image")]
use crate::widgets::Image;
#[cfg(feature = "terminal")]
use crate::widgets::Terminal;
#[cfg(feature = "big-text")]
use crate::widgets::internal::BigTextElement;
use crate::widgets::{
    Animated, AsciiCanvas, Button, Canvas, Center, CenterPin, Chart, Checkbox, ClassDiagram,
    Divider, DocumentView, DragSource, DraggableTabBar, DropTarget, EffectScope, ErDiagram, Flow,
    Flowchart, Frame, GanttDiagram, Graph, Grid, HStack, Heatmap, HexArea, Input, KeyCapture, List,
    MouseRegion, PanView, ProgressBar, ScrollView, Scrollbar, SequenceDiagram, Spacer, Spinner,
    Splitter, StateDiagram, StatusBarLayout, Tabs, Text, VStack, ZStack,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct MeasureContext {
    pub ancestor_integrated_v: bool,
    pub ancestor_integrated_h: bool,
}

impl MeasureContext {
    pub(crate) const NONE: Self = Self {
        ancestor_integrated_v: false,
        ancestor_integrated_h: false,
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MeasureCacheEntry {
    pub max_w: Option<u16>,
    pub max_h: Option<u16>,
    pub avail_w: u16,
    pub avail_h: u16,
    pub context: MeasureContext,
    pub image_measure_epoch: u64,
    pub size: (u16, u16),
}

/// A stable identity used for reconciliation and focus.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Key(Arc<str>);

impl From<&'static str> for Key {
    fn from(s: &'static str) -> Self {
        Self(Arc::from(s))
    }
}

impl From<String> for Key {
    fn from(s: String) -> Self {
        Self(Arc::from(s))
    }
}

impl From<Arc<str>> for Key {
    fn from(s: Arc<str>) -> Self {
        Self(s)
    }
}

impl AsRef<str> for Key {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Accessibility facts a widget supplies about itself. An app-authored
/// [`Element::semantic_name`] takes precedence over `name`.
#[derive(Clone, Default)]
pub(crate) struct SemanticDetail {
    pub(crate) name: Option<Arc<str>>,
    pub(crate) value: Option<Arc<str>>,
    pub(crate) description: Option<Arc<str>>,
    pub(crate) invalid: bool,
    pub(crate) range: Option<crate::automation::SemanticRange>,
    pub(crate) field: Option<FieldParts>,
    /// Which of its siblings this is, wherever the node that draws it goes.
    pub(crate) item: Option<u64>,
}

/// Child positions of a form field that the semantic tree relates to each other.
#[derive(Clone, Copy)]
pub(crate) struct FieldParts {
    pub(crate) control: usize,
    /// The error text, unless the control paints the error itself.
    pub(crate) error: Option<usize>,
}

impl SemanticDetail {
    /// Fill the gaps in what a component declared with what its root supplies.
    pub(crate) fn or(&self, inner: &Self) -> Self {
        let pick = |a: &Option<Arc<str>>, b: &Option<Arc<str>>| a.as_ref().or(b.as_ref()).cloned();
        Self {
            name: pick(&self.name, &inner.name),
            value: pick(&self.value, &inner.value),
            description: pick(&self.description, &inner.description),
            invalid: self.invalid || inner.invalid,
            range: self.range.or(inner.range),
            field: self.field.or(inner.field),
            item: self.item.or(inner.item),
        }
    }
}

/// Bytes of overlay text a description keeps.
const MAX_DESCRIPTION: usize = 2000;

/// A declarative UI node (the Virtual DOM).
#[derive(Clone)]
pub struct Element {
    /// Optional key for stable identity.
    pub(crate) key: Option<Key>,
    /// Optional app-authored identity for automation.
    pub(crate) automation_id: Option<crate::automation::AutomationId>,
    /// Optional semantic role override used by composite widgets.
    pub(crate) semantic_role: Option<crate::automation::SemanticRole>,
    /// Optional accessible name override.
    pub(crate) semantic_name: Option<Arc<str>>,
    /// Defaults and validation state supplied by the widget or a surrounding field.
    pub(crate) semantic_detail: Option<Rc<SemanticDetail>>,
    /// Selection-state override used by composites.
    pub(crate) semantic_selected: Option<bool>,
    /// Expansion-state override used by composites.
    pub(crate) semantic_expanded: Option<bool>,
    /// 1-based hierarchical level override used by composites (e.g. tree items).
    pub(crate) semantic_level: Option<usize>,
    /// Optional live-region politeness override.
    pub(crate) semantic_live: Option<crate::automation::SemanticLive>,
    /// Whether automation must redact this widget's value.
    pub(crate) semantic_hidden: bool,
    pub(crate) semantic_value_sensitive: bool,
    /// Whether pointer presses may acquire focus in this subtree.
    pub(crate) pointer_focus: bool,
    /// The control represents a navigation cursor, e.g. the active calendar day.
    pub(crate) focus_cursor: bool,
    /// Explicit mouse pointer for this element and descendants without an override.
    pub(crate) pointer_shape: Option<crate::style::PointerShape>,
    /// What this element offers when dragged out of the app; see [`Element::host_drag`].
    pub(crate) host_drag: Option<crate::dnd::HostDragSource>,
    /// Optional keyboard focus group configuration; see [`Element::focus_group`].
    pub(crate) focus_group: Option<Rc<crate::app::input::focus_group::BoundFocusGroup>>,
    /// Concrete element kind.
    pub(crate) kind: ElementKind,
    /// Layout constraints for stack sizing.
    pub(crate) layout: LayoutConstraints,
    /// Cached layout hash for repeated layout-only reconciles.
    pub(crate) layout_hash_cache: Cell<Option<u64>>,
    /// Image measure-invalidation epoch when `layout_hash_cache` was computed.
    pub(crate) layout_hash_image_epoch: Cell<u64>,
    /// Small MRU cache for repeated min-size measurements.
    pub(crate) measure_cache: Cell<[Option<MeasureCacheEntry>; 2]>,
    /// Memoized [`crate::widgets::element_subtree_has_split_wrap_sync`] result for this subtree.
    pub(crate) split_wrap_probe_cache: Cell<Option<bool>>,
    /// Memoized visibility-layout presence; retained across scalar-only layout invalidation.
    pub(crate) visibility_layout_probe_cache: Cell<Option<bool>>,
}

impl Element {
    /// Create a new element.
    pub(crate) fn new(kind: ElementKind) -> Self {
        Self {
            key: None,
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
            pointer_shape: None,
            host_drag: None,
            focus_group: None,
            kind,
            layout: LayoutConstraints::default(),
            layout_hash_cache: Cell::new(None),
            layout_hash_image_epoch: Cell::new(0),
            measure_cache: Cell::new([None, None]),
            split_wrap_probe_cache: Cell::new(None),
            visibility_layout_probe_cache: Cell::new(None),
        }
    }

    pub(crate) fn clear_layout_measure_caches(&self) {
        self.layout_hash_cache.set(None);
        self.measure_cache.set([None, None]);
    }

    pub(crate) fn clear_caches(&self) {
        self.clear_layout_measure_caches();
        self.split_wrap_probe_cache.set(None);
        self.visibility_layout_probe_cache.set(None);
    }

    /// Assign a stable sibling key used during reconciliation.
    ///
    /// For all multi-child containers, keyed children are matched by key first,
    /// so identity is preserved across reorders and insertions when tags are
    /// compatible.
    pub fn key(mut self, key: impl Into<Key>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// Assign a tree-wide app-authored automation identity.
    ///
    /// A committed session rejects duplicate IDs in every build. This identity
    /// is independent of the sibling-scoped reconciliation [`Key`].
    #[cfg_attr(feature = "devtools", track_caller)]
    pub fn automation_id(
        mut self,
        automation_id: impl Into<crate::automation::AutomationId>,
    ) -> Self {
        let automation_id = automation_id.into();
        #[cfg(feature = "devtools")]
        let automation_id = automation_id.assigned_here();
        self.automation_id = Some(automation_id);
        self
    }

    /// Mark this widget's semantic value as sensitive.
    ///
    /// Sensitive values are redacted from semantic snapshots and semantic
    /// checkpoint or control-protocol formats. Pixel captures still contain
    /// whatever the widget renders. Marking a container covers the values of the
    /// widgets inside it, but not their names.
    pub fn sensitive_value(mut self, sensitive: bool) -> Self {
        self.semantic_value_sensitive = sensitive;
        self
    }

    /// Override the role exposed in the accessibility tree.
    pub fn semantic_role(mut self, role: crate::automation::SemanticRole) -> Self {
        self.semantic_role = Some(role);
        self
    }

    /// Exclude this element and its descendants from the accessibility tree.
    pub fn semantic_hidden(mut self) -> Self {
        self.semantic_hidden = true;
        self
    }

    /// Set an explicit accessible name for this element.
    pub fn semantic_name(mut self, name: impl Into<Arc<str>>) -> Self {
        self.semantic_name = Some(name.into());
        self
    }

    /// Name the control unless the app or a surrounding field does.
    pub(crate) fn semantic_default_name(self, name: impl Into<Arc<str>>) -> Self {
        self.with_semantic_detail(|detail| detail.name = Some(name.into()))
    }

    pub(crate) fn semantic_value(self, value: impl Into<Arc<str>>) -> Self {
        self.with_semantic_detail(|detail| detail.value = Some(value.into()))
    }

    pub(crate) fn semantic_description(self, description: impl Into<Arc<str>>) -> Self {
        self.with_semantic_detail(|detail| detail.description = Some(description.into()))
    }

    /// Mark a text field as numeric.
    pub(crate) fn semantic_range(self, range: crate::automation::SemanticRange) -> Self {
        self.with_semantic_detail(|detail| detail.range = Some(range))
    }

    pub(crate) fn semantic_field(self, parts: FieldParts) -> Self {
        self.with_semantic_detail(|detail| detail.field = Some(parts))
    }

    /// Report a rejected value and describe why.
    pub(crate) fn semantic_error(self, message: impl Into<Arc<str>>) -> Self {
        self.with_semantic_detail(|detail| {
            detail.description = Some(message.into());
            detail.invalid = true;
        })
    }

    /// Text a reader would get from this subtree, on one line and cut when very long, or `None`
    /// when it has none or hides it. Works on content that is not mounted, such as a closed tooltip.
    pub(crate) fn descriptive_text(&self) -> Option<Arc<str>> {
        let mut words = String::new();
        self.collect_text(&mut words)?;
        (!words.is_empty()).then(|| words.into())
    }

    /// Returns `None` once a sensitive element rules out the whole text.
    fn collect_text(&self, out: &mut String) -> Option<()> {
        let mut push = |text: &str| {
            for word in text.split_whitespace() {
                let space = (!out.is_empty()).then_some(' ');
                for ch in space.into_iter().chain(word.chars()) {
                    if out.len() >= MAX_DESCRIPTION {
                        if !out.ends_with('…') {
                            out.push('…');
                        }
                        return;
                    }
                    out.push(ch);
                }
            }
        };
        if self.semantic_hidden {
            return Some(());
        }
        if self.semantic_value_sensitive {
            return None;
        }
        let default = || self.semantic_detail.as_ref()?.name.as_ref();
        if let Some(name) = self.semantic_name.as_ref().or_else(default) {
            push(name);
            return Some(());
        }
        match &self.kind {
            ElementKind::Text(text) if text.spans.len() == 1 => push(&text.spans[0].content),
            ElementKind::Text(text) => {
                let text: String = text.spans.iter().map(|s| s.content.as_ref()).collect();
                push(&text);
            }
            #[cfg(feature = "big-text")]
            ElementKind::BigText(big) => push(&big.widget.text.plain_content()),
            #[cfg(feature = "image")]
            ElementKind::Image(image) => push(image.alt.as_deref().unwrap_or_default()),
            ElementKind::Popover(popover) => popover.trigger.collect_text(out)?,
            kind => {
                for child in kind.children() {
                    child.collect_text(out)?;
                }
            }
        }
        Some(())
    }

    fn with_semantic_detail(mut self, edit: impl FnOnce(&mut SemanticDetail)) -> Self {
        edit(Rc::make_mut(self.semantic_detail.get_or_insert_default()));
        self
    }

    /// Apply facts declared on a component to the root it rendered.
    pub(crate) fn overlay_semantic_detail(&mut self, outer: Option<Rc<SemanticDetail>>) {
        self.semantic_detail = match (outer, self.semantic_detail.take()) {
            (Some(outer), Some(inner)) => Some(Rc::new(outer.or(&inner))),
            (outer, inner) => outer.or(inner),
        };
    }

    /// Give this element a semantic ID of its own within its parent. An option that takes its key,
    /// and so its node, from a sibling needs it, or a screen reader sees one option renamed
    /// instead of focus on another. Never use label text.
    pub(crate) fn semantic_item(self, item: impl std::hash::Hash) -> Self {
        let item = crate::widgets::item_ids::identity_hash(item);
        self.with_semantic_detail(|detail| detail.item = Some(item))
    }

    pub(crate) fn semantic_selected(mut self, selected: bool) -> Self {
        self.semantic_selected = Some(selected);
        self
    }

    pub(crate) fn semantic_expanded(mut self, expanded: bool) -> Self {
        self.semantic_expanded = Some(expanded);
        self
    }

    pub(crate) fn semantic_level(mut self, level: usize) -> Self {
        self.semantic_level = Some(level);
        self
    }

    /// Mark this element as an accessibility live region so assistive technologies announce
    /// changes without moving focus.
    pub fn semantic_live(mut self, live: crate::automation::SemanticLive) -> Self {
        self.semantic_live = Some(live);
        self
    }

    /// Set whether pointer presses may acquire focus from this element or its descendants.
    ///
    /// Hit testing and pointer callbacks are unchanged. Programmatic focus and Tab traversal are
    /// controlled separately by `request_focus` and widget-specific `tab_stop` settings.
    pub fn pointer_focus(mut self, pointer_focus: bool) -> Self {
        self.pointer_focus = pointer_focus;
        self.clear_caches();
        self
    }

    /// Override the automatic mouse pointer in this subtree.
    ///
    /// A descendant's explicit override takes precedence. The host terminal must support OSC 22.
    pub fn pointer_shape(mut self, shape: crate::style::PointerShape) -> Self {
        self.pointer_shape = Some(shape);
        self
    }

    /// Let the user drag this element out of the app, to other applications.
    ///
    /// When a drag begins over the element, in a host terminal that supports drag and drop (see
    /// [`crate::dnd`]), `source` decides what it offers. An item a descendant offers, such as a
    /// row of a [`List`] with its own `host_drag`, comes first.
    pub fn host_drag(mut self, source: crate::dnd::HostDragSource) -> Self {
        self.host_drag = Some(source);
        self
    }

    /// Attach a [`FocusGroup`](crate::FocusGroup) to navigate focusable descendants with arrow
    /// keys, Home/End, and optional type-to-search.
    pub fn focus_group(mut self, group: crate::core::focus_group::FocusGroup) -> Self {
        self.focus_group = Some(Rc::new(
            crate::app::input::focus_group::BoundFocusGroup::new(group),
        ));
        self.clear_caches();
        self
    }

    /// Assign a path-independent persistence key for a nested component.
    ///
    /// Unlike [`key`](Self::key), which only disambiguates siblings at the same
    /// resolved container path, `component_state_key` makes the component's
    /// instance (and therefore its state) survive *ancestor* reshaping: wrapping
    /// or unwrapping parent containers, context providers, portals, or other
    /// restructuring that would normally invalidate the path-based reuse.
    ///
    /// Give each mounted component a unique state key. On a move, compatible
    /// widgets in its live subtree retain focus, selection and scroll offsets.
    /// Changing the state key or component type starts a new instance.
    ///
    /// Applies only to elements produced from [`crate::child`].
    pub fn component_state_key(mut self, key: impl Into<Key>) -> Self {
        if let ElementKind::Component(component) = &mut self.kind {
            component.state_key = Some(key.into());
        }
        self
    }

    /// Set minimum width constraint. See [`LayoutConstraints::min_w`] for semantics.
    pub fn min_width(mut self, w: Length) -> Self {
        self.layout.min_w = w;
        self.clear_caches();
        self
    }

    /// Set minimum height constraint. See [`LayoutConstraints::min_h`] for semantics.
    pub fn min_height(mut self, h: Length) -> Self {
        self.layout.min_h = h;
        self.clear_caches();
        self
    }

    /// Set maximum width constraint. See [`LayoutConstraints::max_w`] for semantics.
    ///
    /// When the new max is a concrete `Px` value smaller than the current `min_w`,
    /// `min_w` is capped so that `clamp_width` does not override the max.
    pub fn max_width(mut self, w: Length) -> Self {
        self.layout.max_w = Some(w);
        if let (Length::Px(max_px), Length::Px(min_px)) = (w, self.layout.min_w)
            && min_px > max_px
        {
            self.layout.min_w = Length::Px(max_px);
        }
        self.clear_caches();
        self
    }

    /// Set maximum height constraint. See [`LayoutConstraints::max_h`] for semantics.
    ///
    /// When the new max is a concrete `Px` value smaller than the current `min_h`,
    /// `min_h` is capped so that `clamp_height` does not override the max.
    pub fn max_height(mut self, h: Length) -> Self {
        self.layout.max_h = Some(h);
        if let (Length::Px(max_px), Length::Px(min_px)) = (h, self.layout.min_h)
            && min_px > max_px
        {
            self.layout.min_h = Length::Px(max_px);
        }
        self.clear_caches();
        self
    }

    /// Mark whether this element's cross-axis size can change when its
    /// main-axis allocation changes. See [`LayoutConstraints::reflows`].
    pub fn reflows(mut self, reflows: bool) -> Self {
        self.layout.reflows = reflows;
        self.clear_caches();
        self
    }

    /// Set this element's stack shrink priority. See
    /// [`LayoutConstraints::shrink_priority`].
    pub fn shrink_priority(mut self, priority: ShrinkPriority) -> Self {
        self.layout.shrink_priority = priority;
        self.clear_caches();
        self
    }

    pub(crate) fn with_layout(mut self, layout: LayoutConstraints) -> Self {
        self.layout = layout;
        self.clear_caches();
        self
    }

    pub(crate) fn layout_constraints(&self) -> crate::style::EffectiveLayoutConstraints {
        use crate::style::{EffectiveLayoutConstraints, MaxBound, MinBound};

        match &self.kind {
            ElementKind::Group(group) => group.child.layout_constraints().merge_outer(self.layout),
            ElementKind::EffectScope(scope) => scope
                .child
                .as_deref()
                .map(|child| child.layout_constraints().merge_outer(self.layout))
                .unwrap_or_else(|| EffectiveLayoutConstraints::from(self.layout)),
            ElementKind::Animated(animated) => {
                if animated.height.is_some()
                    || (animated.collapse_visibility && animated.visibility.is_some())
                {
                    let mut layout = animated.child.layout_constraints().merge_outer(self.layout);
                    layout.min_h = MinBound::from_length(self.layout.min_h);
                    layout.max_h = MaxBound::from_option(self.layout.max_h);
                    layout.focus_min_h = self.layout.focus_min_h;
                    layout.collapse_h = self.layout.collapse_h;
                    layout.force_compact = false;
                    layout
                } else {
                    animated.child.layout_constraints().merge_outer(self.layout)
                }
            }
            ElementKind::DragSource(source) => source
                .child
                .as_deref()
                .map(|child| child.layout_constraints().merge_outer(self.layout))
                .unwrap_or_else(|| EffectiveLayoutConstraints::from(self.layout)),
            ElementKind::DropTarget(target) => target
                .child
                .as_deref()
                .map(|child| child.layout_constraints().merge_outer(self.layout))
                .unwrap_or_else(|| EffectiveLayoutConstraints::from(self.layout)),
            ElementKind::MouseRegion(region) => region
                .child
                .as_deref()
                .map(|child| child.layout_constraints().merge_outer(self.layout))
                .unwrap_or_else(|| EffectiveLayoutConstraints::from(self.layout)),
            ElementKind::ThemeProvider(tp) => {
                tp.child.layout_constraints().merge_outer(self.layout)
            }
            ElementKind::ContextProvider(cp) => {
                cp.child.layout_constraints().merge_outer(self.layout)
            }
            ElementKind::Memo(_) => EffectiveLayoutConstraints::from(self.layout),
            _ => EffectiveLayoutConstraints::from(self.layout),
        }
    }

    pub(crate) fn contains_unexpanded_component(&self) -> bool {
        matches!(self.kind, ElementKind::Component(_))
            || self
                .kind
                .children()
                .into_iter()
                .any(Self::contains_unexpanded_component)
    }

    /// Replace the child of the `Group` with the matching scope, clearing all
    /// cached layout/measurement state on the replacement path.
    pub(crate) fn replace_group_child_by_scope(
        &mut self,
        scope: ScopeId,
        replacement: &mut Option<Element>,
    ) -> bool {
        if let ElementKind::Group(group) = &mut self.kind
            && group.scope == scope
        {
            if let Some(replacement) = replacement.take() {
                *group.child = replacement;
                self.clear_caches();
                return true;
            }
            return false;
        }

        let replaced = self
            .kind
            .children_mut()
            .iter_mut()
            .any(|child| child.replace_group_child_by_scope(scope, replacement));
        if replaced {
            self.clear_caches();
        }
        replaced
    }

    /// Replace the children of every `Group` whose scope has an entry in `replacements` in a
    /// single pass, removing each matched entry. Clears cached layout/measurement state on
    /// every replacement path.
    ///
    /// The walk continues into a replaced child, so a replacement for a descendant scope still
    /// applies inside its ancestor's fresh subtree. Entries left in the map matched nothing.
    pub(crate) fn replace_group_children_by_scope(
        &mut self,
        replacements: &mut FxHashMap<ScopeId, Element>,
    ) -> bool {
        if replacements.is_empty() {
            return false;
        }

        let mut replaced = false;
        if let ElementKind::Group(group) = &mut self.kind
            && let Some(replacement) = replacements.remove(&group.scope)
        {
            *group.child = replacement;
            replaced = true;
        }

        for child in self.kind.children_mut() {
            if replacements.is_empty() {
                break;
            }
            replaced |= child.replace_group_children_by_scope(replacements);
        }
        if replaced {
            self.clear_caches();
        }
        replaced
    }
}

/// Concrete element kinds.
#[derive(Clone)]
#[allow(clippy::large_enum_variant)]
pub(crate) enum ElementKind {
    /// Static or dynamic text.
    Text(Text),
    /// ASCII art text.
    #[cfg(feature = "big-text")]
    BigText(BigTextElement),
    /// ASCII canvas grid (also handles frame sequences).
    AsciiCanvas(AsciiCanvas),

    /// Clickable, focusable button.
    Button(Box<Button>),
    /// An application-defined cell surface.
    CustomWidget(Box<crate::widgets::CustomWidget>),
    /// Single-line text input.
    Input(Box<Input>),
    /// Protocol-aware image widget.
    #[cfg(feature = "image")]
    Image(Image),
    /// Vertically scrolling list.
    List(Box<List>),
    /// Multi-line text input.
    TextArea(Box<crate::widgets::TextArea>),
    /// Hex/ASCII binary data viewer.
    HexArea(Box<HexArea>),
    /// Terminal viewport.
    #[cfg(feature = "terminal")]
    Terminal(Box<Terminal>),
    /// Popover overlay.
    Popover(crate::widgets::Popover),
    Portal(Portal),
    /// Table with columns and rows.
    Table(Box<crate::widgets::Table>),
    /// Tab bar.
    Tabs(Box<Tabs>),
    /// Draggable tab bar.
    DraggableTabBar(Box<DraggableTabBar>),
    /// Nested component.
    Component(crate::core::nested::ComponentElement),
    /// Internal layout-transparent wrapper.
    Group(Group),
    /// Subtree color/effect post-processing wrapper.
    EffectScope(EffectScope),
    /// Animated wrapper (opacity + height transitions).
    Animated(Animated),
    /// Drag source wrapper.
    DragSource(DragSource),
    /// Drop target wrapper.
    DropTarget(DropTarget),
    /// Pointer-interaction region wrapper.
    MouseRegion(MouseRegion),
    /// Scrollable vertical container.
    ScrollView(Box<ScrollView>),
    /// Two-dimensional pan viewport.
    PanView(PanView),
    /// Vertical stack layout.
    VStack(VStack),
    /// Horizontal stack layout.
    HStack(HStack),
    /// CSS-like explicit grid layout.
    Grid(Grid),
    /// Horizontal wrapping flow layout.
    Flow(Flow),
    /// Absolute-positioned child layout.
    Canvas(Canvas),
    /// Mermaid-style flowchart visualization.
    Flowchart(Box<Diagram<Flowchart>>),
    /// Overlay stack layout.
    ZStack(ZStack),
    /// Centering helper for overlays/modals.
    Center(Center),
    /// Center-pinned layout with collision-aware top/bottom zones.
    CenterPin(CenterPin),
    /// Framed container with optional border labels.
    Frame(Frame),
    /// Divider line.
    Divider(Divider),
    /// Scrollbar linked to a scroll view elsewhere.
    Scrollbar(Scrollbar),
    /// Flexible empty space.
    Spacer(Spacer),
    /// Invisible focus target that hands every key to one handler.
    KeyCapture(KeyCapture),
    /// Sparkline chart.
    Sparkline(Box<Diagram<crate::widgets::Sparkline>>),
    /// Multi-series chart.
    Chart(Box<Diagram<Chart>>),
    /// Node-edge graph visualization.
    Graph(Box<Diagram<Graph>>),
    /// UML sequence diagram visualization.
    SequenceDiagram(Box<Diagram<SequenceDiagram>>),
    /// UML class diagram visualization.
    ClassDiagram(Box<Diagram<ClassDiagram>>),
    /// UML state diagram visualization.
    StateDiagram(Box<Diagram<StateDiagram>>),
    /// Entity-relationship diagram visualization.
    ErDiagram(Box<Diagram<ErDiagram>>),
    /// Gantt timeline diagram visualization.
    GanttDiagram(Box<Diagram<GanttDiagram>>),
    /// Internal status bar layout container.
    StatusBarLayout(StatusBarLayout),
    /// Heatmap visualization.
    Heatmap(Diagram<Heatmap>),
    /// Checkbox toggle.
    Checkbox(Box<Checkbox>),
    /// Progress bar.
    ProgressBar(Box<crate::widgets::common::number::Numeric<ProgressBar>>),
    /// Slider.
    Slider(Box<crate::widgets::common::number::Numeric<crate::widgets::Slider>>),
    /// Loading spinner.
    Spinner(Spinner<crate::SpinnerFrames>),
    /// Resizable splitter container.
    Splitter(Splitter),
    /// Read-only rich text document viewer.
    DocumentView(Box<DocumentView>),
    /// Deferred theme application wrapper (consumed during expansion).
    ThemeProvider(Box<ThemeProviderElement>),
    /// Deferred typed context provider (consumed during expansion).
    ContextProvider(Box<ContextProviderElement>),
    /// In-view memoized subtree wrapper.
    Memo(MemoElement),
}

/// Generate the `dimensions()` match arms from the widget manifest.
macro_rules! impl_element_dimensions {
    (
        @direct [ $($v:ident,)* ]
        @direct_gated [ $($gv:ident => $gf:literal,)* ]
        @direct_no_hash [ $($dnh:ident,)* ]
        @direct_no_hash_gated [ $($dnhg:ident => $dnhgf:literal,)* ]
        @props_dims [ $($pd:ident,)* ]
        @const_auto_hash [ $($cah:ident,)* ]
        @const_auto_hash_gated [ $($cahg:ident => $cahgf:literal,)* ]
        @const_flex [ $($cf:ident,)* ]
        @const_flex_no_hash [ $($cfnh:ident,)* ]
        @no_dims [ $($nd:ident,)* ]
        @element_only_const_auto [ $($eo:ident,)* ]
    ) => {
        impl ElementKind {
            /// Returns the `(width, height)` dimensions for this element kind, if applicable.
            ///
            /// Returns `None` for variants that need recursive delegation (Group,
            /// MouseRegion, Popover) or special per-axis handling (Frame).
            pub(crate) fn dimensions(&self) -> Option<(Length, Length)> {
                match self {
                    // Standard widgets with direct width/height fields
                    $( Self::$v(w) => Some((w.width, w.height)), )*
                    $( Self::$dnh(w) => Some((w.width, w.height)), )*
                    $( #[cfg(feature = $gf)] Self::$gv(w) => Some((w.width, w.height)), )*
                    $( #[cfg(feature = $dnhgf)] Self::$dnhg(w) => Some((w.width, w.height)), )*

                    // Containers with props struct
                    $( Self::$pd(w) => Some((w.props.width, w.props.height)), )*

                    // Always-constant dimensions: Auto
                    $( Self::$cah(_) )|* $( | Self::$eo(_) )* => {
                        Some((Length::Auto, Length::Auto))
                    }
                    $( #[cfg(feature = $cahgf)] Self::$cahg(_) => {
                        Some((Length::Auto, Length::Auto))
                    } )*

                    // Always-constant dimensions: Flex(1)
                    $( Self::$cf(_) )|* $( | Self::$cfnh(_) )* => {
                        Some((Length::Flex(1), Length::Flex(1)))
                    }

                    // Special cases: delegation or per-axis logic - handled by caller
                    $( Self::$nd(_) )|* => None,
                }
            }
        }
    };
}

for_all_widget_variants!(impl_element_dimensions);

impl ElementKind {
    /// Returns references to all `Element` children of this variant.
    ///
    /// Leaf widgets and `Component` (which is expanded before layout) return
    /// an empty collection. Container variants return children in a consistent
    /// order: for named slots (e.g. Frame header/child, CenterPin top/center/bottom),
    /// only `Some` slots are included.
    pub(crate) fn children(&self) -> SmallVec<[&Element; 4]> {
        match self {
            Self::Group(g) => SmallVec::from_buf_and_len([g.child.as_ref(); 4], 1),
            Self::ThemeProvider(tp) => SmallVec::from_buf_and_len([&tp.child; 4], 1),
            Self::ContextProvider(cp) => SmallVec::from_buf_and_len([&cp.child; 4], 1),
            Self::Portal(p) => SmallVec::from_buf_and_len([p.content.as_ref(); 4], 1),
            Self::Popover(p) => {
                smallvec::smallvec![p.trigger.as_ref(), p.content.as_ref()]
            }
            Self::EffectScope(e) => match &e.child {
                Some(c) => SmallVec::from_buf_and_len([c.as_ref(); 4], 1),
                None => SmallVec::new(),
            },
            Self::Animated(a) => SmallVec::from_buf_and_len([a.child.as_ref(); 4], 1),
            Self::DragSource(ds) => {
                let mut out = SmallVec::new();
                if let Some(c) = &ds.child {
                    out.push(c.as_ref());
                }
                if let Some(c) = &ds.preview_element {
                    out.push(c.as_ref());
                }
                out
            }
            Self::DropTarget(dt) => match &dt.child {
                Some(c) => SmallVec::from_buf_and_len([c.as_ref(); 4], 1),
                None => SmallVec::new(),
            },
            Self::MouseRegion(m) => match &m.child {
                Some(c) => SmallVec::from_buf_and_len([c.as_ref(); 4], 1),
                None => SmallVec::new(),
            },
            Self::Center(c) => match &c.child {
                Some(c) => SmallVec::from_buf_and_len([c.as_ref(); 4], 1),
                None => SmallVec::new(),
            },
            Self::CenterPin(cp) => {
                let mut out = SmallVec::new();
                if let Some(c) = &cp.top {
                    out.push(c.as_ref());
                }
                if let Some(c) = &cp.center {
                    out.push(c.as_ref());
                }
                if let Some(c) = &cp.bottom {
                    out.push(c.as_ref());
                }
                out
            }
            Self::StatusBarLayout(layout) => smallvec::smallvec![
                layout.left.as_ref(),
                layout.center.as_ref(),
                layout.right.as_ref()
            ],
            Self::Frame(f) => {
                let mut out = SmallVec::new();
                if let Some(c) = &f.header {
                    out.push(c.as_ref());
                }
                if let Some(c) = &f.child {
                    out.push(c.as_ref());
                }
                out
            }
            Self::Divider(d) => match &d.label {
                Some(c) => SmallVec::from_buf_and_len([c.as_ref(); 4], 1),
                None => SmallVec::new(),
            },
            Self::ScrollView(sv) => sv.children.iter().collect(),
            Self::PanView(pan) => match &pan.child {
                Some(c) => SmallVec::from_buf_and_len([c.as_ref(); 4], 1),
                None => SmallVec::new(),
            },
            Self::VStack(v) => v.children.iter().collect(),
            Self::HStack(h) => h.children.iter().collect(),
            Self::Grid(g) => g.items.iter().map(|i| &i.element).collect(),
            Self::Flow(f) => f.children.iter().collect(),
            Self::Canvas(c) => c.items.iter().map(|i| &i.element).collect(),
            Self::ZStack(z) => z.children.iter().collect(),
            Self::Splitter(sp) => sp.children.iter().collect(),
            _ => SmallVec::new(),
        }
    }

    /// Returns mutable references to all `Element` children of this variant.
    ///
    /// Same semantics as [`children`](Self::children) but with `&mut` access.
    pub(crate) fn children_mut(&mut self) -> SmallVec<[&mut Element; 4]> {
        match self {
            Self::Group(g) => smallvec::smallvec![g.child.as_mut()],
            Self::ThemeProvider(tp) => smallvec::smallvec![&mut tp.child],
            Self::ContextProvider(cp) => smallvec::smallvec![&mut cp.child],
            Self::Portal(p) => smallvec::smallvec![p.content.as_mut()],
            Self::Popover(p) => {
                smallvec::smallvec![p.trigger.as_mut(), p.content.as_mut()]
            }
            Self::EffectScope(e) => match &mut e.child {
                Some(c) => smallvec::smallvec![c.as_mut()],
                None => SmallVec::new(),
            },
            Self::Animated(a) => smallvec::smallvec![a.child.as_mut()],
            Self::DragSource(ds) => {
                let mut out = SmallVec::new();
                if let Some(c) = &mut ds.child {
                    out.push(c.as_mut());
                }
                if let Some(c) = &mut ds.preview_element {
                    out.push(c.as_mut());
                }
                out
            }
            Self::DropTarget(dt) => match &mut dt.child {
                Some(c) => smallvec::smallvec![c.as_mut()],
                None => SmallVec::new(),
            },
            Self::MouseRegion(m) => match &mut m.child {
                Some(c) => smallvec::smallvec![c.as_mut()],
                None => SmallVec::new(),
            },
            Self::Center(c) => match &mut c.child {
                Some(c) => smallvec::smallvec![c.as_mut()],
                None => SmallVec::new(),
            },
            Self::CenterPin(cp) => {
                let mut out = SmallVec::new();
                if let Some(c) = &mut cp.top {
                    out.push(c.as_mut());
                }
                if let Some(c) = &mut cp.center {
                    out.push(c.as_mut());
                }
                if let Some(c) = &mut cp.bottom {
                    out.push(c.as_mut());
                }
                out
            }
            Self::StatusBarLayout(layout) => smallvec::smallvec![
                layout.left.as_mut(),
                layout.center.as_mut(),
                layout.right.as_mut()
            ],
            Self::Frame(f) => {
                let mut out = SmallVec::new();
                if let Some(c) = &mut f.header {
                    out.push(c.as_mut());
                }
                if let Some(c) = &mut f.child {
                    out.push(c.as_mut());
                }
                out
            }
            Self::Divider(d) => match &mut d.label {
                Some(c) => smallvec::smallvec![c.as_mut()],
                None => SmallVec::new(),
            },
            Self::ScrollView(sv) => sv.children.iter_mut().collect(),
            Self::PanView(pan) => match &mut pan.child {
                Some(c) => smallvec::smallvec![c.as_mut()],
                None => SmallVec::new(),
            },
            Self::VStack(v) => v.children.iter_mut().collect(),
            Self::HStack(h) => h.children.iter_mut().collect(),
            Self::Grid(g) => g.items.iter_mut().map(|i| &mut i.element).collect(),
            Self::Flow(f) => f.children.iter_mut().collect(),
            Self::Canvas(c) => c.items.iter_mut().map(|i| &mut i.element).collect(),
            Self::ZStack(z) => z.children.iter_mut().collect(),
            Self::Splitter(sp) => sp.children.iter_mut().collect(),
            _ => SmallVec::new(),
        }
    }
}

/// A deferred theme application wrapper, consumed during component expansion.
#[derive(Clone)]
pub(crate) struct ThemeProviderElement {
    pub theme: std::rc::Rc<Theme>,
    pub child: Element,
}

/// A deferred typed context provider wrapper, consumed during expansion.
#[derive(Clone)]
pub(crate) struct ContextProviderElement {
    pub value: Arc<dyn Any>,
    pub equals: fn(&dyn Any, &dyn Any) -> bool,
    pub child: Element,
}

impl ContextProviderElement {
    pub(crate) fn new<T>(value: T, child: Element) -> Self
    where
        T: Clone + PartialEq + 'static,
    {
        Self {
            value: Arc::new(value),
            equals: context_value_equals::<T>,
            child,
        }
    }
}

fn context_value_equals<T: PartialEq + 'static>(a: &dyn Any, b: &dyn Any) -> bool {
    a.downcast_ref::<T>() == b.downcast_ref::<T>()
}

/// A layout-transparent wrapper node used to preserve scoping boundaries.
#[derive(Clone)]
pub(crate) struct Group {
    pub scope: ScopeId,
    pub movable: bool,
    pub child: Box<Element>,
}

impl crate::layout::hash::LayoutHash for Group {
    fn layout_hash(
        &self,
        hasher: &mut impl std::hash::Hasher,
        recurse: &dyn Fn(&Element) -> Option<u64>,
    ) -> Option<()> {
        use std::hash::Hash;
        recurse(self.child.as_ref())?.hash(hasher);
        Some(())
    }
}

/// Extension trait for ergonomically building `Element`s.
///
/// These methods consume the widget and return `Element`, not the original
/// widget type, so they must always be the **last calls** in a builder chain.
/// Placing them before widget-specific methods causes a compile error because
/// `Element` does not expose widget setters.
///
/// If a constraint is needed mid-chain, add it as a dedicated builder method
/// on that widget (see `Toast::max_width` as an example).
pub trait IntoElement: Into<Element> + Sized {
    /// Convert into an element and assign a stable sibling key used during
    /// multi-child container reconciliation.
    fn key(self, key: impl Into<Key>) -> Element {
        self.into().key(key)
    }

    /// Convert into an element and assign a tree-wide automation identity.
    #[cfg_attr(feature = "devtools", track_caller)]
    fn automation_id(self, automation_id: impl Into<crate::automation::AutomationId>) -> Element {
        self.into().automation_id(automation_id)
    }

    /// Convert into an element and set semantic-value sensitivity.
    fn sensitive_value(self, sensitive: bool) -> Element {
        self.into().sensitive_value(sensitive)
    }

    /// Convert into an element and control pointer focus acquisition for its subtree.
    fn pointer_focus(self, pointer_focus: bool) -> Element {
        self.into().pointer_focus(pointer_focus)
    }

    /// Convert into an element and override its mouse pointer. See [`Element::pointer_shape`].
    fn pointer_shape(self, shape: crate::style::PointerShape) -> Element {
        self.into().pointer_shape(shape)
    }

    /// Convert into an element that can be dragged out of the app. See [`Element::host_drag`].
    fn host_drag(self, source: crate::dnd::HostDragSource) -> Element {
        self.into().host_drag(source)
    }

    /// Convert into an element and attach a [`FocusGroup`](crate::FocusGroup). See
    /// [`Element::focus_group`].
    fn focus_group(self, group: crate::core::focus_group::FocusGroup) -> Element {
        self.into().focus_group(group)
    }

    /// Convert into an element and assign a path-independent component state
    /// key. See [`Element::component_state_key`].
    fn component_state_key(self, key: impl Into<Key>) -> Element {
        self.into().component_state_key(key)
    }

    /// Set minimum width constraint. See [`LayoutConstraints::min_w`] for semantics.
    fn min_width(self, w: Length) -> Element {
        self.into().min_width(w)
    }

    /// Set minimum height constraint. See [`LayoutConstraints::min_h`] for semantics.
    fn min_height(self, h: Length) -> Element {
        self.into().min_height(h)
    }

    /// Set maximum width constraint. See [`LayoutConstraints::max_w`] for semantics.
    fn max_width(self, w: Length) -> Element {
        self.into().max_width(w)
    }

    /// Set maximum height constraint. See [`LayoutConstraints::max_h`] for semantics.
    fn max_height(self, h: Length) -> Element {
        self.into().max_height(h)
    }

    /// Mark whether this element reflows when its main-axis allocation changes.
    fn reflows(self, reflows: bool) -> Element {
        self.into().reflows(reflows)
    }

    /// Set this element's stack shrink priority.
    fn shrink_priority(self, priority: ShrinkPriority) -> Element {
        self.into().shrink_priority(priority)
    }
}

impl<T> IntoElement for T where T: Into<Element> + Sized {}

impl Default for Element {
    /// Creates a zero-cost placeholder element (empty [`Spacer`]).
    ///
    /// This is primarily used by [`std::mem::take`] inside theme application
    /// to avoid deep-cloning children.
    fn default() -> Self {
        Element::new(ElementKind::Spacer(Spacer::default()))
    }
}

#[cfg(test)]
mod tests {
    use rustc_hash::FxHashMap;

    use super::{Element, ElementKind, Group, MeasureCacheEntry, MeasureContext};
    use crate::callback::ScopeId;
    use crate::core::memo::Memo;
    use crate::overlay::{DismissPolicy, OverlayLayer, OverlayPlacement, PointerCapture, Portal};
    use crate::style::Theme;
    use crate::widgets::{ContextProvider, Divider, Grid, Splitter, Text, ThemeProvider};

    const TARGET_SCOPE: ScopeId = ScopeId(42);

    fn scoped_group(label: &str) -> Element {
        Element::new(ElementKind::Group(Group {
            scope: TARGET_SCOPE,
            movable: false,
            child: Box::new(Text::new(label).into()),
        }))
    }

    fn replacement() -> Element {
        Text::new("new").into()
    }

    fn mark_caches(element: &Element) {
        element.layout_hash_cache.set(Some(99));
        element.measure_cache.set([
            Some(MeasureCacheEntry {
                max_w: Some(1),
                max_h: Some(1),
                avail_w: 1,
                avail_h: 1,
                context: MeasureContext::NONE,
                image_measure_epoch: 0,
                size: (1, 1),
            }),
            None,
        ]);
        element.split_wrap_probe_cache.set(Some(true));
        element.visibility_layout_probe_cache.set(Some(false));
    }

    fn text_contents(element: &Element, out: &mut Vec<String>) {
        if let ElementKind::Text(text) = &element.kind {
            out.push(text.plain_content());
        }
        for child in element.kind.children() {
            text_contents(child, out);
        }
    }

    fn group_for_scope(element: &Element, scope: ScopeId) -> Option<&Element> {
        if let ElementKind::Group(group) = &element.kind
            && group.scope == scope
        {
            return Some(element);
        }
        element
            .kind
            .children()
            .into_iter()
            .find_map(|child| group_for_scope(child, scope))
    }

    fn assert_replaces_through_wrapper(mut root: Element) {
        mark_caches(&root);
        let group = group_for_scope(&root, TARGET_SCOPE).expect("target group before replace");
        mark_caches(group);

        let mut replacement = Some(replacement());
        assert!(
            root.replace_group_child_by_scope(TARGET_SCOPE, &mut replacement),
            "scope replacement should succeed"
        );
        assert!(replacement.is_none());

        let mut texts = Vec::new();
        text_contents(&root, &mut texts);
        assert!(texts.contains(&"new".to_string()), "texts: {texts:?}");
        assert!(!texts.contains(&"old".to_string()), "texts: {texts:?}");
        assert_eq!(root.layout_hash_cache.get(), None);
        assert_eq!(root.measure_cache.get(), [None, None]);
        assert_eq!(root.split_wrap_probe_cache.get(), None);
        assert_eq!(root.visibility_layout_probe_cache.get(), None);

        let group = group_for_scope(&root, TARGET_SCOPE).expect("target group after replace");
        assert_eq!(group.layout_hash_cache.get(), None);
        assert_eq!(group.measure_cache.get(), [None, None]);
        assert_eq!(group.split_wrap_probe_cache.get(), None);
        assert_eq!(group.visibility_layout_probe_cache.get(), None);
    }

    #[test]
    fn replace_group_child_traverses_children_mut_wrappers() {
        let portal = Element::new(ElementKind::Portal(Portal {
            layer: OverlayLayer::Modal,
            content: Box::new(scoped_group("old")),
            placement: OverlayPlacement::Center {
                reserve_height: None,
            },
            dismiss_policy: DismissPolicy::None,
            on_close: None,
            backdrop: None,
            backdrop_spotlight: Vec::new(),
            chrome: None,
            captures_focus: false,
            auto_focus: false,
            captures_pointer: PointerCapture::None,
            animation: None,
        }));

        let cases: Vec<(&str, Element)> = vec![
            ("grid", Grid::new().child(scoped_group("old")).into()),
            (
                "splitter",
                Splitter::vertical().child(scoped_group("old")).into(),
            ),
            (
                "divider_label",
                Divider::horizontal().label(scoped_group("old")).into(),
            ),
            (
                "theme_provider",
                ThemeProvider::new(Theme::default())
                    .child(scoped_group("old"))
                    .into(),
            ),
            (
                "context_provider",
                ContextProvider::new(7u32).child(scoped_group("old")).into(),
            ),
            ("portal", portal),
        ];

        for (_name, root) in cases {
            assert_replaces_through_wrapper(root);
        }
    }

    #[test]
    fn replace_group_children_by_scope_splices_every_scope_in_one_pass() {
        fn group(scope: u32, child: Element) -> Element {
            Element::new(ElementKind::Group(Group {
                scope: ScopeId(scope),
                movable: false,
                child: Box::new(child),
            }))
        }

        let mut root: Element = Grid::new()
            .child(group(1, Text::new("a").into()))
            .child(group(2, Text::new("b").into()))
            .into();
        mark_caches(&root);

        // Scope 3 lives only inside scope 2's fresh subtree; scope 9 matches nothing.
        let mut replacements = FxHashMap::default();
        replacements.insert(ScopeId(1), Text::new("a2").into());
        replacements.insert(ScopeId(2), group(3, Text::new("stale").into()));
        replacements.insert(ScopeId(3), Text::new("c2").into());
        replacements.insert(ScopeId(9), Text::new("lost").into());

        assert!(root.replace_group_children_by_scope(&mut replacements));
        assert_eq!(
            replacements.keys().copied().collect::<Vec<_>>(),
            [ScopeId(9)]
        );
        assert_eq!(root.layout_hash_cache.get(), None);

        let mut texts = Vec::new();
        text_contents(&root, &mut texts);
        assert_eq!(texts, ["a2", "c2"]);
    }

    #[test]
    fn replace_group_child_does_not_expand_unresolved_memo_builders() {
        let mut root = Memo::with_call_site(1, 1).build(|| scoped_group("old"));
        let mut replacement = Some(replacement());
        assert!(!root.replace_group_child_by_scope(TARGET_SCOPE, &mut replacement));

        let mut texts = Vec::new();
        text_contents(
            &replacement.expect("unexpanded memo keeps replacement"),
            &mut texts,
        );
        assert_eq!(texts, ["new".to_string()]);
    }
}
