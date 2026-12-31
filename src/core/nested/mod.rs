use rustc_hash::{FxHashMap, FxHashSet};
use std::any::{Any, TypeId};
use std::cell::Cell;
#[cfg(feature = "devtools")]
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;

use crate::callback::{CommandTx, Dispatcher, ScopeId};
use crate::core::component::{KeyUpdate, Update, UpdateLevel};
use crate::core::context_value::ContextScope;
use crate::core::element::MeasureCacheEntry;
use crate::core::element::{Element, ElementKind, Group, Key};
use crate::core::event::KeyEvent;
use crate::core::runtime_env::RuntimeEnv;
use crate::style::{LayoutConstraints, Rect};
use crate::utils::arena::Arena;
use crate::utils::diff::reuse_plan;

pub mod any_props;
pub mod element;
pub mod erased;
pub mod host;

mod expansion;
#[cfg(all(feature = "dev-reload", not(target_arch = "wasm32")))]
mod reload;

pub(crate) use element::ComponentElement;
pub(crate) use erased::{ComponentEvent, ComponentMount, EmptyComponent, ErasedComponent};
pub(crate) use host::{ComponentId, HostState};

use host::{ContainerPath, ContainerTag, MemoCacheEntry, PathSegment, SegmentId, segment_id};

/// Trim a `std::any::type_name` string to a short display form.
///
/// Strips module paths while preserving generic arguments, e.g.
/// `app::Panel<alloc::string::String>` → `Panel<String>`.
pub(crate) fn short_type_name(full: &str) -> String {
    let mut out = String::with_capacity(full.len());
    let mut pending = String::new();
    for ch in full.chars() {
        match ch {
            ':' => {
                pending.clear();
            }
            '<' | '>' | ',' | ' ' | '&' | '(' | ')' | '[' | ']' => {
                out.push_str(&pending);
                pending.clear();
                out.push(ch);
            }
            _ => pending.push(ch),
        }
    }
    out.push_str(&pending);
    out
}

#[cfg(feature = "devtools")]
thread_local! {
    static FRAME_DIAGNOSTICS: RefCell<FrameDiagnostics> =
        const { RefCell::new(FrameDiagnostics::new()) };
}

/// One exclusive `view()` sample collected during a frame.
#[cfg(feature = "devtools")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ViewTimingSample {
    pub miss: Option<MemoMissReason>,
    pub scope: ScopeId,
    pub name: Arc<str>,
    pub duration: std::time::Duration,
}

#[cfg(feature = "devtools")]
pub(crate) const VIEW_TIMING_CAP: usize = 512;

/// Enable per-frame diagnostics collection (view timings, memo miss reasons).
///
/// Set by the runner each frame from `metrics && visible && !suppressed` so
/// hidden-panel devtools builds skip everything beyond the plain hit/miss
/// counters.
#[cfg(feature = "devtools")]
pub(crate) fn set_frame_diagnostics_enabled(enabled: bool) {
    FRAME_DIAGNOSTICS.with_borrow_mut(|frame| frame.enabled = enabled);
}

#[cfg(feature = "devtools")]
pub(crate) fn frame_diagnostics_enabled() -> bool {
    FRAME_DIAGNOSTICS.with_borrow(|frame| frame.enabled)
}

#[cfg(feature = "devtools")]
pub(crate) fn record_view_timing(
    scope: ScopeId,
    name: Arc<str>,
    duration: std::time::Duration,
    miss: Option<MemoMissReason>,
) {
    FRAME_DIAGNOSTICS.with_borrow_mut(|frame| {
        if !frame.enabled || frame.timings.len() >= VIEW_TIMING_CAP {
            return;
        }
        frame.timings.push(ViewTimingSample {
            miss,
            scope,
            name,
            duration,
        });
    });
}

/// Frame diagnostics gathered so far, set aside while another app or the DevTools panel runs.
#[cfg(feature = "devtools")]
#[derive(Default)]
pub(crate) struct FrameDiagnostics {
    enabled: bool,
    memo: MemoFrameStats,
    timings: Vec<ViewTimingSample>,
}

#[cfg(feature = "devtools")]
impl FrameDiagnostics {
    const fn new() -> Self {
        Self {
            enabled: false,
            memo: MemoFrameStats {
                hits: 0,
                misses: 0,
                reasons: Vec::new(),
            },
            timings: Vec::new(),
        }
    }

    pub(crate) fn replace_current(self) -> Self {
        FRAME_DIAGNOSTICS.replace(self)
    }
}

#[cfg(feature = "devtools")]
pub(crate) fn take_view_timings() -> Vec<ViewTimingSample> {
    FRAME_DIAGNOSTICS.with_borrow_mut(|frame| std::mem::take(&mut frame.timings))
}

/// Aggregated exclusive `view()` time for one component scope in a frame.
#[cfg(feature = "devtools")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AggregatedViewTiming {
    pub name: Arc<str>,
    pub scope: ScopeId,
    pub duration: std::time::Duration,
    pub calls: u32,
}

/// Aggregate per-scope view samples into top-N timings by total duration.
#[cfg(feature = "devtools")]
pub(crate) fn aggregate_view_timings(
    samples: &[ViewTimingSample],
    limit: usize,
) -> Vec<AggregatedViewTiming> {
    use rustc_hash::FxHashMap;
    let mut by_scope: FxHashMap<ScopeId, (Arc<str>, std::time::Duration, u32)> =
        FxHashMap::default();
    for sample in samples {
        let entry = by_scope
            .entry(sample.scope)
            .or_insert_with(|| (Arc::clone(&sample.name), std::time::Duration::ZERO, 0));
        entry.1 = entry.1.saturating_add(sample.duration);
        entry.2 = entry.2.saturating_add(1);
    }
    let mut out: Vec<_> = by_scope
        .into_iter()
        .map(|(scope, (name, duration, calls))| AggregatedViewTiming {
            name,
            scope,
            duration,
            calls,
        })
        .collect();
    out.sort_by(|a, b| {
        b.duration
            .cmp(&a.duration)
            .then_with(|| a.name.cmp(&b.name))
    });
    if out.len() > limit {
        out.truncate(limit);
    }
    out
}

/// Why a component or in-view `Memo` failed to retain its cached subtree.
#[cfg(feature = "devtools")]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum MemoMissReason {
    NoCache,
    KeyChanged,
    SelfDirty,
    DependencyChanged(MemoDependencyKind),
    RetainedChildRefreshFailed,
    ViewMemoNoCache,
    ViewMemoDepsChanged,
    ViewMemoStructureChanged,
}

/// Which memo dependency drifted when a retain check failed.
#[cfg(feature = "devtools")]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum MemoDependencyKind {
    Theme,
    Focus,
    Hover,
    Scroll,
    MouseCapture,
    Viewport,
    Transition,
    HostTerminalColors,
    HostCell,
    Context(&'static str),
}

/// Per-frame memo counters drained into DevTools metrics.
#[cfg(feature = "devtools")]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct MemoFrameStats {
    pub hits: u32,
    pub misses: u32,
    pub reasons: Vec<(MemoMissReason, u32)>,
}

#[cfg(feature = "devtools")]
fn increment_memo_hit_counter() {
    FRAME_DIAGNOSTICS.with_borrow_mut(|frame| frame.memo.hits = frame.memo.hits.wrapping_add(1));
}

#[cfg(feature = "devtools")]
fn record_memo_miss(reason: MemoMissReason) {
    FRAME_DIAGNOSTICS.with_borrow_mut(|frame| {
        frame.memo.misses = frame.memo.misses.wrapping_add(1);
        if !frame.enabled {
            return;
        }
        let reasons = &mut frame.memo.reasons;
        if let Some((_, count)) = reasons.iter_mut().find(|(r, _)| *r == reason) {
            *count = count.saturating_add(1);
        } else {
            reasons.push((reason, 1));
        }
    });
}

#[cfg(feature = "devtools")]
pub(crate) fn take_memo_frame_stats() -> MemoFrameStats {
    let mut memo = FRAME_DIAGNOSTICS.with_borrow_mut(|frame| std::mem::take(&mut frame.memo));
    memo.reasons.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| format!("{a:?}").cmp(&format!("{b:?}")))
    });
    memo.reasons.truncate(4);
    memo
}

#[cfg(feature = "devtools")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MemoRetainFacts {
    has_cache: bool,
    self_dirty: bool,
    key_matches: bool,
}

/// Classify why a memoized component failed to retain. Only called for
/// components with a `memo_key`; plain components never enter the stats.
#[cfg(feature = "devtools")]
fn classify_component_miss(
    facts: MemoRetainFacts,
    dep: Option<MemoDependencyKind>,
) -> MemoMissReason {
    if !facts.has_cache {
        return MemoMissReason::NoCache;
    }
    if facts.self_dirty {
        return MemoMissReason::SelfDirty;
    }
    if !facts.key_matches {
        return MemoMissReason::KeyChanged;
    }
    MemoMissReason::DependencyChanged(dep.unwrap_or(MemoDependencyKind::Theme))
}

/// Short overlay label for a memo miss reason.
#[cfg(feature = "devtools")]
pub(crate) fn memo_miss_reason_label(reason: MemoMissReason) -> String {
    match reason {
        MemoMissReason::NoCache => "no-cache".into(),
        MemoMissReason::KeyChanged => "key".into(),
        MemoMissReason::SelfDirty => "dirty".into(),
        MemoMissReason::DependencyChanged(MemoDependencyKind::Theme) => "dep:theme".into(),
        MemoMissReason::DependencyChanged(MemoDependencyKind::Focus) => "dep:focus".into(),
        MemoMissReason::DependencyChanged(MemoDependencyKind::Hover) => "dep:hover".into(),
        MemoMissReason::DependencyChanged(MemoDependencyKind::Scroll) => "dep:scroll".into(),
        MemoMissReason::DependencyChanged(MemoDependencyKind::MouseCapture) => {
            "dep:mouse-capture".into()
        }
        MemoMissReason::DependencyChanged(MemoDependencyKind::Viewport) => "dep:viewport".into(),
        MemoMissReason::DependencyChanged(MemoDependencyKind::Transition) => {
            "dep:transition".into()
        }
        MemoMissReason::DependencyChanged(MemoDependencyKind::HostTerminalColors) => {
            "dep:host-colors".into()
        }
        MemoMissReason::DependencyChanged(MemoDependencyKind::HostCell) => "dep:host-cell".into(),
        MemoMissReason::DependencyChanged(MemoDependencyKind::Context(name)) => {
            format!("dep:ctx({})", short_type_name(name))
        }
        MemoMissReason::RetainedChildRefreshFailed => "child-refresh".into(),
        MemoMissReason::ViewMemoNoCache => "view-cache".into(),
        MemoMissReason::ViewMemoDepsChanged => "view-deps".into(),
        MemoMissReason::ViewMemoStructureChanged => "view-structure".into(),
    }
}

#[derive(Clone, Debug)]
struct ComponentSpec {
    key: Option<Key>,
    type_id: TypeId,
}

struct ComponentEntry {
    id: ComponentId,
    scope: ScopeId,
    type_id: TypeId,
    key: Option<Key>,
    state_key: Option<Key>,
    parent: Option<ComponentId>,
    host: HostState,
    epoch: u32,
    component: Box<dyn ErasedComponent>,
    /// Trimmed type name for DevTools overlays (`short_type_name`).
    display_name: Arc<str>,
    /// Full `type_name` for tracing spans.
    full_name: &'static str,
    initialized: bool,
    /// Theme override from the nearest ancestor `ThemeProvider`, if any.
    /// `None` means this component inherits the current app-wide theme (`self.env.active_theme`).
    provider_theme: Option<std::rc::Rc<crate::style::Theme>>,
    contexts: ContextScope,
    cached_element: Option<Element>,
    last_memo_key: Option<u64>,
    memo_deps: crate::core::runtime_env::MemoDependencySnapshot,
    self_dirty: bool,
    descendant_dirty: bool,
}

impl ComponentEntry {
    // All descendants of a provider share its immutable theme. The component
    // environment copies it only when the effective theme has changed.
    fn sync_theme(&mut self, env: &RuntimeEnv) {
        match &self.provider_theme {
            Some(theme) => self.component.set_scoped_theme(theme, true),
            None => self
                .component
                .set_scoped_theme(&env.active_theme.borrow(), false),
        }
    }

    fn empty(id: ComponentId) -> Self {
        Self {
            id,
            scope: ScopeId(0),
            type_id: TypeId::of::<()>(),
            key: None,
            state_key: None,
            parent: None,
            host: HostState::default(),
            epoch: 0,
            component: Box::new(EmptyComponent),
            display_name: Arc::from("<mount-failed>"),
            full_name: "<mount-failed>",
            initialized: false,
            provider_theme: None,
            contexts: ContextScope::default(),
            cached_element: None,
            last_memo_key: None,
            memo_deps: crate::core::runtime_env::MemoDependencySnapshot::default(),
            self_dirty: false,
            descendant_dirty: false,
        }
    }

    fn reset_for_reuse(&mut self, id: ComponentId) {
        self.id = id;
        self.state_key = None;
        self.epoch = 0;
        self.initialized = false;
        self.contexts = ContextScope::default();
        self.cached_element = None;
        self.last_memo_key = None;
        self.memo_deps = crate::core::runtime_env::MemoDependencySnapshot::default();
        self.self_dirty = false;
        self.descendant_dirty = false;
        // display_name / full_name are kept across reuse — the next mount that
        // actually replaces the component will rewrite them.
    }

    fn reset_for_free(&mut self) {
        self.component.unmount();
        self.scope = ScopeId(0);
        self.type_id = TypeId::of::<()>();
        self.key = None;
        self.state_key = None;
        self.parent = None;
        self.host = HostState::default();
        self.epoch = 0;
        self.component = Box::new(EmptyComponent);
        self.display_name = Arc::from("<mount-failed>");
        self.full_name = "<mount-failed>";
        self.initialized = false;
        self.provider_theme = None;
        self.contexts = ContextScope::default();
        self.cached_element = None;
        self.last_memo_key = None;
        self.memo_deps = crate::core::runtime_env::MemoDependencySnapshot::default();
        self.self_dirty = false;
        self.descendant_dirty = false;
    }
}

impl Drop for ComponentEntry {
    fn drop(&mut self) {
        if self.initialized {
            self.component.unmount();
            self.initialized = false;
        }
    }
}

/// Runtime registry for nested component instances.
pub(crate) struct ComponentRegistry {
    dispatcher: Dispatcher,
    command_tx: CommandTx,
    env: RuntimeEnv,
    arena: Arena<ComponentEntry, ComponentId>,
    scope_to_id: FxHashMap<ScopeId, ComponentId>,
    /// Path-independent component identity index. Populated by components
    /// declared with [`Element::component_state_key`]; consulted in
    /// [`Self::expand_children`] before the usual path-based reuse plan.
    state_key_index: FxHashMap<Key, ComponentId>,
    #[cfg(all(feature = "dev-reload", not(target_arch = "wasm32")))]
    pub(crate) reload: Option<Box<reload::Reload>>,
    epoch: u32,
    next_scope: u32,
    mount_requests_full: bool,
    #[cfg(test)]
    pub(crate) parent_scope_lookups: Cell<usize>,
    /// Theme stack used during expansion. When a `ThemeProvider` is being
    /// expanded, its theme is pushed here so that child `Component` entries
    /// can record it for later use in `refresh_scope_in_place`.
    theme_stack: Vec<std::rc::Rc<crate::style::Theme>>,
    /// Typed context stack used during expansion.
    active_context: ContextScope,
    context_generation: u64,
}

pub(crate) struct ComponentRegistryConfig {
    pub(crate) dispatcher: Dispatcher,
    pub(crate) command_tx: CommandTx,
    pub(crate) env: RuntimeEnv,
}

struct ExpandElementParams {
    parent: Option<ComponentId>,
    key: Option<Key>,
    metadata: ElementMetadata,
    pointer_focus: bool,
    layout: LayoutConstraints,
    kind: ElementKind,
    index_in_parent: usize,
    epoch: u32,
    viewport: Rect,
}

struct ElementMetadata {
    automation_id: Option<crate::automation::AutomationId>,
    semantic_role: Option<crate::automation::SemanticRole>,
    semantic_name: Option<Arc<str>>,
    semantic_detail: Option<Rc<crate::core::element::SemanticDetail>>,
    semantic_selected: Option<bool>,
    semantic_expanded: Option<bool>,
    semantic_level: Option<usize>,
    semantic_live: Option<crate::automation::SemanticLive>,
    semantic_hidden: bool,
    semantic_value_sensitive: bool,
    focus_cursor: bool,
    pointer_shape: Option<crate::style::PointerShape>,
    host_drag: Option<crate::dnd::HostDragSource>,
    focus_group: Option<Rc<crate::app::input::focus_group::BoundFocusGroup>>,
}

impl ElementMetadata {
    fn rebuild(
        self,
        key: Option<Key>,
        pointer_focus: bool,
        kind: ElementKind,
        layout: LayoutConstraints,
    ) -> Element {
        Element {
            key,
            automation_id: self.automation_id,
            semantic_role: self.semantic_role,
            semantic_name: self.semantic_name,
            semantic_detail: self.semantic_detail,
            semantic_selected: self.semantic_selected,
            semantic_expanded: self.semantic_expanded,
            semantic_level: self.semantic_level,
            semantic_live: self.semantic_live,
            semantic_hidden: self.semantic_hidden,
            semantic_value_sensitive: self.semantic_value_sensitive,
            focus_cursor: self.focus_cursor,
            pointer_shape: self.pointer_shape,
            host_drag: self.host_drag,
            focus_group: self.focus_group,
            pointer_focus,
            kind,
            layout,
            layout_hash_cache: Cell::new(None),
            layout_hash_image_epoch: Cell::new(0),
            measure_cache: Cell::new([None::<MeasureCacheEntry>, None]),
            split_wrap_probe_cache: Cell::new(None),
            visibility_layout_probe_cache: Cell::new(None),
        }
    }

    fn apply_to(self, mut element: Element) -> Element {
        if self.automation_id.is_some() {
            element.automation_id = self.automation_id;
        }
        if self.semantic_role.is_some() {
            element.semantic_role = self.semantic_role;
        }
        if self.semantic_name.is_some() {
            element.semantic_name = self.semantic_name;
        }
        element.overlay_semantic_detail(self.semantic_detail);
        if self.semantic_selected.is_some() {
            element.semantic_selected = self.semantic_selected;
        }
        if self.semantic_expanded.is_some() {
            element.semantic_expanded = self.semantic_expanded;
        }
        if self.semantic_level.is_some() {
            element.semantic_level = self.semantic_level;
        }
        if self.semantic_live.is_some() {
            element.semantic_live = self.semantic_live;
        }
        element.semantic_hidden |= self.semantic_hidden;
        element.semantic_value_sensitive |= self.semantic_value_sensitive;
        element.focus_cursor |= self.focus_cursor;
        element.pointer_shape = element.pointer_shape.or(self.pointer_shape);
        if element.host_drag.is_none() {
            element.host_drag = self.host_drag;
        }
        if element.focus_group.is_none() {
            element.focus_group = self.focus_group;
        }
        element
    }
}

struct ExpandVecContainerParams {
    parent: Option<ComponentId>,
    key: Option<Key>,
    tag: ContainerTag,
    index_in_parent: usize,
    epoch: u32,
    viewport: Rect,
}

pub(crate) struct ScopeRefreshResult {
    pub(crate) scope: ScopeId,
    pub(crate) theme: crate::style::Theme,
    pub(crate) expanded: Element,
}

impl ComponentRegistry {
    pub(crate) fn new(config: ComponentRegistryConfig) -> Self {
        let ComponentRegistryConfig {
            dispatcher,
            command_tx,
            env,
        } = config;

        Self {
            dispatcher,
            command_tx,
            env,
            arena: Arena::new(),
            scope_to_id: FxHashMap::default(),
            state_key_index: FxHashMap::default(),
            #[cfg(all(feature = "dev-reload", not(target_arch = "wasm32")))]
            reload: None,
            epoch: 0,
            next_scope: 2,
            mount_requests_full: false,
            #[cfg(test)]
            parent_scope_lookups: Cell::default(),
            theme_stack: Vec::new(),
            active_context: ContextScope::default(),
            context_generation: 1,
        }
    }

    pub(crate) fn begin_epoch(&mut self) -> u32 {
        self.epoch = self.epoch.wrapping_add(1).max(1);
        self.epoch
    }

    pub(crate) fn is_valid(&self, id: ComponentId) -> bool {
        self.arena.is_valid(id)
    }

    /// Whether a mounted component's view asked where focus is before focus reached `generation`.
    pub(crate) fn any_view_read_focus_before(&self, generation: u64) -> bool {
        self.arena
            .iter_active()
            .any(|entry| entry.initialized && entry.memo_deps.read_focus_before(generation))
    }

    /// Trimmed component display name for a mounted scope, if still valid.
    #[cfg_attr(not(feature = "devtools"), allow(dead_code))]
    pub(crate) fn display_name_for_scope(&self, scope: ScopeId) -> Option<Arc<str>> {
        let id = self.scope_to_id.get(&scope).copied()?;
        if !self.is_valid(id) {
            return None;
        }
        Some(Arc::clone(&self.arena.get(id).display_name))
    }

    /// The scope of a mounted component id, if still valid.
    #[cfg(feature = "devtools")]
    pub(crate) fn scope_for_id(&self, id: ComponentId) -> Option<ScopeId> {
        self.is_valid(id).then(|| self.arena.get(id).scope)
    }

    /// Full `type_name` for a mounted component id, if still valid.
    #[allow(dead_code)] // consumed by DevTools / profiling spans
    pub(crate) fn full_name_for_id(&self, id: ComponentId) -> Option<&'static str> {
        if !self.is_valid(id) {
            return None;
        }
        Some(self.arena.get(id).full_name)
    }

    fn resolve_entry_theme(
        &self,
        provider_theme: Option<&crate::style::Theme>,
    ) -> (crate::style::Theme, bool) {
        match provider_theme {
            Some(theme) => (theme.clone(), true),
            None => (self.env.active_theme.borrow().clone(), false),
        }
    }

    pub(crate) fn update_by_scope(
        &mut self,
        scope: ScopeId,
        msg: Box<dyn Any>,
    ) -> crate::Result<Update> {
        let Some(id) = self.scope_to_id.get(&scope).copied() else {
            return Ok(Update::none());
        };
        if !self.is_valid(id) {
            return Ok(Update::none());
        }
        let entry = self.arena.get_mut(id);
        entry.sync_theme(&self.env);
        let update = entry.component.update(msg)?;
        if update.is_dirty() {
            self.mark_dirty_path(id);
        }
        Ok(update)
    }

    pub(crate) fn on_key_by_scope(&mut self, scope: ScopeId, key: KeyEvent) -> KeyUpdate {
        let Some(id) = self.scope_to_id.get(&scope).copied() else {
            return KeyUpdate::unhandled(Update::none());
        };
        if !self.is_valid(id) {
            return KeyUpdate::unhandled(Update::none());
        }
        let entry = self.arena.get_mut(id);
        entry.sync_theme(&self.env);
        let update = entry.component.on_key(key);
        if update.update.is_dirty() {
            self.mark_dirty_path(id);
        }
        update
    }

    pub(crate) fn on_paste_by_scope(
        &mut self,
        scope: ScopeId,
        text: &str,
        origin: crate::PasteOrigin,
    ) -> KeyUpdate {
        let Some(id) = self.scope_to_id.get(&scope).copied() else {
            return KeyUpdate::unhandled(Update::none());
        };
        if !self.is_valid(id) {
            return KeyUpdate::unhandled(Update::none());
        }
        let entry = self.arena.get_mut(id);
        entry.sync_theme(&self.env);
        let update = entry.component.on_paste(text, origin);
        if update.update.is_dirty() {
            self.mark_dirty_path(id);
        }
        update
    }

    /// Walk the expanded trees in order, including children of retained components.
    pub(crate) fn broadcast<'a>(
        &mut self,
        trees: impl IntoIterator<Item = &'a Element>,
        event: ComponentEvent<'_>,
        updates: &mut VecDeque<(ScopeId, UpdateLevel)>,
    ) {
        let mut visited = FxHashSet::default();
        visited.reserve(self.scope_to_id.len());
        for tree in trees {
            visit_component_scopes(tree, &mut |scope| {
                if visited.insert(scope) {
                    self.deliver_event(scope, event, updates);
                }
            });
        }
    }

    fn deliver_event(
        &mut self,
        scope: ScopeId,
        event: ComponentEvent<'_>,
        updates: &mut VecDeque<(ScopeId, UpdateLevel)>,
    ) {
        let Some(id) = self.scope_to_id.get(&scope).copied() else {
            return;
        };
        if !self.is_valid(id) || !self.arena.get(id).initialized {
            return;
        }
        let entry = self.arena.get_mut(id);
        entry.sync_theme(&self.env);
        let level = entry
            .component
            .on_event(event)
            .run(&self.command_tx, &self.env);
        if level != UpdateLevel::None {
            self.mark_dirty_path(id);
            updates.push_back((scope, level));
        }
    }

    pub(crate) fn take_mount_requests_full(&mut self) -> bool {
        std::mem::take(&mut self.mount_requests_full)
    }

    pub(crate) fn has_nested_components(&self) -> bool {
        !self.scope_to_id.is_empty()
    }

    /// Whether `scope` names a mounted component: the root, or a nested instance that survived the
    /// latest sweep.
    pub(crate) fn is_mounted_scope(&self, scope: ScopeId) -> bool {
        scope == ScopeId(1)
            || self
                .scope_to_id
                .get(&scope)
                .is_some_and(|&id| self.is_valid(id))
    }

    pub(crate) fn parent_scope(&self, scope: ScopeId) -> Option<ScopeId> {
        #[cfg(test)]
        self.parent_scope_lookups
            .set(self.parent_scope_lookups.get() + 1);
        let id = self.scope_to_id.get(&scope).copied()?;
        if !self.is_valid(id) {
            return None;
        }
        let entry = self.arena.get(id);
        match entry.parent {
            None => Some(ScopeId(1)),
            Some(parent) => {
                if self.is_valid(parent) {
                    Some(self.arena.get(parent).scope)
                } else {
                    Some(ScopeId(1))
                }
            }
        }
    }

    pub(crate) fn ancestor_scopes(&self, scope: ScopeId) -> impl Iterator<Item = ScopeId> + '_ {
        std::iter::successors(self.parent_scope(scope), |&parent| {
            self.parent_scope(parent)
        })
    }

    pub(crate) fn mount(
        &mut self,
        element: &ComponentElement,
        key: Option<Key>,
        parent: Option<ComponentId>,
        reuse: Option<ComponentId>,
        epoch: u32,
    ) -> ComponentId {
        let provider_theme = self.theme_stack.last().cloned();

        if let Some(id) = reuse
            && self.is_valid(id)
        {
            // Reuse is valid when types match. For state-keyed components we
            // intentionally tolerate the stable user-level `key` changing,
            // since the state key is the authoritative identity.
            let (type_matches, key_matches) = {
                let entry = self.arena.get(id);
                (
                    entry.type_id == element.type_id,
                    entry.key == key || element.state_key.is_some(),
                )
            };
            if type_matches && key_matches {
                {
                    let entry = self.arena.get_mut(id);
                    entry.epoch = epoch;
                    entry.parent = parent;
                    entry.key = key;
                }
                self.update_state_key_on_entry(id, element.state_key.clone());
                let entry = self.arena.get_mut(id);
                entry.provider_theme = provider_theme;
                entry.contexts.reparent(&self.active_context);
                entry.sync_theme(&self.env);
                if !entry.component.props_equal(&element.props) {
                    let update = entry.component.set_props(element.props.clone());
                    entry.self_dirty = true;
                    update.run(&self.command_tx, &self.env);
                }
                return id;
            }
        }

        let scope = ScopeId(self.next_scope);
        self.next_scope = self.next_scope.wrapping_add(1).max(2);

        let (current_theme, has_provider) = self.resolve_entry_theme(provider_theme.as_deref());
        let mut env = self.env.clone();
        env.active_theme = std::rc::Rc::new(std::cell::RefCell::new(current_theme));
        env.active_theme_generation = std::rc::Rc::new(std::cell::Cell::new(1));
        env.has_provider_theme = std::rc::Rc::new(std::cell::Cell::new(has_provider));
        let contexts = self.active_context.child();
        env.contexts = contexts.clone();

        let component: Box<dyn ErasedComponent> = match (element.factory)(ComponentMount {
            scope,
            dispatcher: self.dispatcher.clone(),
            env,
            props: element.props.clone(),
        }) {
            Ok(c) => c,
            Err(e) => {
                #[cfg(feature = "profiling-tracing")]
                tracing::error!("component mount failed: {e}");
                let _ = e;
                Box::new(EmptyComponent)
            }
        };

        let full_name = component.component_name();
        let display_name: Arc<str> = Arc::from(short_type_name(full_name));

        let id = self.alloc();
        let entry = ComponentEntry {
            id,
            scope,
            type_id: element.type_id,
            key,
            state_key: None,
            parent,
            host: HostState::default(),
            epoch,
            component,
            display_name,
            full_name,
            initialized: false,
            provider_theme,
            contexts,
            cached_element: None,
            last_memo_key: None,
            memo_deps: crate::core::runtime_env::MemoDependencySnapshot::default(),
            self_dirty: false,
            descendant_dirty: false,
        };

        self.scope_to_id.insert(scope, id);
        *self.arena.get_mut(id) = entry;
        self.update_state_key_on_entry(id, element.state_key.clone());

        id
    }

    /// Keep `state_key_index` in sync with the entry's current state key.
    ///
    /// Removes any prior index entry pointing at `id`, removes any index
    /// entry under the new key that points at a *different* (possibly stale)
    /// id, and finally installs `id` under `new_key` if `Some`.
    fn update_state_key_on_entry(&mut self, id: ComponentId, new_key: Option<Key>) {
        let old_key = self.arena.get(id).state_key.clone();
        if old_key == new_key {
            if let Some(key) = &new_key {
                // Ensure the index still points at us (in case another
                // instance transiently overwrote it).
                self.state_key_index.insert(key.clone(), id);
            }
            return;
        }
        if let Some(old) = &old_key
            && self.state_key_index.get(old) == Some(&id)
        {
            self.state_key_index.remove(old);
        }
        if let Some(new) = &new_key {
            self.state_key_index.insert(new.clone(), id);
        }
        self.arena.get_mut(id).state_key = new_key;
    }

    fn mark_dirty_path(&mut self, id: ComponentId) {
        let mut current = Some(id);
        let mut is_origin = true;

        while let Some(component_id) = current {
            if !self.is_valid(component_id) {
                break;
            }

            let parent = {
                let entry = self.arena.get_mut(component_id);
                if is_origin {
                    entry.self_dirty = true;
                } else {
                    entry.descendant_dirty = true;
                }
                entry.parent
            };

            current = parent;
            is_origin = false;
        }
    }

    pub(crate) fn expand_in_host(
        &mut self,
        host: &mut HostState,
        parent: Option<ComponentId>,
        root: Element,
        epoch: u32,
        viewport: Rect,
    ) -> Element {
        host.begin_render();
        if !expansion::needs_expansion(&root) {
            // The previous tree may still own slots that have to leave this host.
            host.finish_render();
            return root;
        }

        let mut path = vec![PathSegment {
            tag: ContainerTag::Root,
            id: SegmentId::Index(0),
        }];

        let mut out = self.expand_children(host, parent, &mut path, vec![root], epoch, viewport);
        let root = out
            .pop()
            .unwrap_or_else(|| crate::widgets::Text::new("").into());

        host.finish_render();
        root
    }

    fn expand_component_instance(
        &mut self,
        id: ComponentId,
        epoch: u32,
        viewport: Rect,
    ) -> Element {
        if !self.is_valid(id) {
            return crate::widgets::Text::new("").into();
        }

        #[cfg(feature = "devtools")]
        let memoized;
        #[cfg(feature = "devtools")]
        let mut retain_facts = MemoRetainFacts {
            has_cache: false,
            self_dirty: false,
            key_matches: false,
        };
        #[cfg(feature = "devtools")]
        let mut dep_mismatch = None;

        let can_retain = {
            let entry = self.arena.get_mut(id);
            entry.sync_theme(&self.env);
            entry.component.set_viewport(viewport);

            if !entry.initialized {
                let level = entry.component.init().run(&self.command_tx, &self.env);
                self.mount_requests_full |= level == UpdateLevel::Full;
                entry.initialized = true;
            }

            let memo_key = entry.component.memo_key();
            #[cfg(feature = "devtools")]
            {
                memoized = memo_key.is_some();
            }
            #[cfg(feature = "devtools")]
            if memoized && frame_diagnostics_enabled() {
                retain_facts.has_cache = entry.cached_element.is_some();
                retain_facts.self_dirty = entry.self_dirty;
                retain_facts.key_matches = entry.last_memo_key == memo_key;
                if retain_facts.has_cache
                    && !retain_facts.self_dirty
                    && retain_facts.key_matches
                    && !entry.component.memo_dependencies_match(&entry.memo_deps)
                {
                    dep_mismatch = entry.component.memo_dependency_mismatch(&entry.memo_deps);
                }
            }
            let can_retain = memo_key.is_some()
                && entry.cached_element.is_some()
                && !entry.self_dirty
                && entry.last_memo_key == memo_key
                && entry.component.memo_dependencies_match(&entry.memo_deps);

            if can_retain {
                entry.last_memo_key = memo_key;
            }

            can_retain
        };

        if can_retain {
            let needs_descendant_refresh = self
                .direct_child_ids(id)
                .into_iter()
                .any(|child_id| self.component_subtree_needs_refresh(child_id));

            let mut cached = self
                .arena
                .get(id)
                .cached_element
                .clone()
                .unwrap_or_else(|| crate::widgets::Text::new("").into());

            if needs_descendant_refresh
                && !self.refresh_retained_children(id, &mut cached, epoch, viewport)
            {
                #[cfg(feature = "devtools")]
                record_memo_miss(MemoMissReason::RetainedChildRefreshFailed);
                return self.render_component_instance(
                    id,
                    epoch,
                    viewport,
                    #[cfg(feature = "devtools")]
                    Some(MemoMissReason::RetainedChildRefreshFailed),
                );
            }

            // The cached subtree still contains mounted children, even when their
            // views and the parent's view were all skipped.
            visit_component_scopes(&cached, &mut |scope| {
                if let Some(id) = self.scope_to_id.get(&scope).copied() {
                    self.keep_mounted(id, epoch);
                }
            });

            // Count the hit only once the retain actually succeeded; the
            // fallback above records a miss instead.
            #[cfg(feature = "devtools")]
            increment_memo_hit_counter();

            if self.is_valid(id) {
                let entry = self.arena.get_mut(id);
                entry.cached_element = Some(cached.clone());
                entry.self_dirty = false;
                entry.descendant_dirty = false;
            }

            return cached;
        }

        // Only memoized components participate in the hit/miss stats: counting
        // every plain component render as a "miss" pins the hit rate at 0% in
        // apps that memoize few components, which measures nothing.
        #[cfg(feature = "devtools")]
        let miss = memoized.then(|| classify_component_miss(retain_facts, dep_mismatch));
        #[cfg(feature = "devtools")]
        if let Some(reason) = miss {
            record_memo_miss(reason);
        }

        self.render_component_instance(
            id,
            epoch,
            viewport,
            #[cfg(feature = "devtools")]
            miss,
        )
    }

    pub(crate) fn refresh_scope_in_place(
        &mut self,
        scope: ScopeId,
        viewport: Rect,
    ) -> Option<ScopeRefreshResult> {
        if scope == ScopeId(1) {
            return None;
        }

        let id = self.scope_to_id.get(&scope).copied()?;
        if !self.is_valid(id) {
            return None;
        }

        let (theme, _) = self.resolve_entry_theme(self.arena.get(id).provider_theme.as_deref());
        #[cfg(feature = "profiling-tracing")]
        let _refresh_span = {
            let full_name = self.arena.get(id).full_name;
            let scope = self.arena.get(id).scope.0;
            tracing::trace_span!("component.refresh", component = full_name, scope = scope)
                .entered()
        };
        let expanded = self.expand_component_instance(id, self.epoch, viewport);
        let (splice_scope, expanded_for_splice) =
            self.propagate_cached_replacement_to_ancestors(id, &expanded);
        self.refresh_pending_dirty_flags(self.arena.get(id).parent);

        Some(ScopeRefreshResult {
            scope: splice_scope,
            theme,
            expanded: expanded_for_splice,
        })
    }

    fn render_component_instance(
        &mut self,
        id: ComponentId,
        epoch: u32,
        viewport: Rect,
        #[cfg(feature = "devtools")] miss: Option<MemoMissReason>,
    ) -> Element {
        let (element, mut host, memo_key, memo_deps) = {
            let entry = self.arena.get_mut(id);
            // Start dependency capture before memo_key() so that any context
            // reads inside memo_key() itself are recorded.
            entry.component.begin_memo_dependency_capture();
            let memo_key = entry.component.memo_key();
            #[cfg(feature = "devtools")]
            let view_start = web_time::Instant::now();
            #[cfg(feature = "profiling-tracing")]
            let _view_span = tracing::trace_span!(
                "component.view",
                component = entry.full_name,
                scope = entry.scope.0
            )
            .entered();
            let element = {
                crate::probe_bucket!(crate::alloc_probe::VIEW);
                entry.component.view()
            };
            #[cfg(feature = "devtools")]
            record_view_timing(
                entry.scope,
                Arc::clone(&entry.display_name),
                view_start.elapsed(),
                miss,
            );
            let memo_deps = entry.component.finish_memo_dependency_capture();
            let host = std::mem::take(&mut entry.host);
            (element, host, memo_key, memo_deps)
        };

        // Scoped refreshes can start at any depth with no ancestor expansion.
        let contexts = self.arena.get(id).contexts.clone();
        let outer = std::mem::replace(&mut self.active_context, contexts);
        let expanded = self.expand_in_host(&mut host, Some(id), element, epoch, viewport);
        self.active_context = outer;

        if self.is_valid(id) {
            let entry = self.arena.get_mut(id);
            entry.host = host;
            entry.cached_element = memo_key.map(|_| expanded.clone());
            entry.last_memo_key = memo_key;
            entry.memo_deps = memo_deps;
            entry.self_dirty = false;
            entry.descendant_dirty = false;
        }

        expanded
    }

    fn direct_child_ids(&self, id: ComponentId) -> Vec<ComponentId> {
        if !self.is_valid(id) {
            return Vec::new();
        }

        let mut out = Vec::new();
        let host = &self.arena.get(id).host;
        // A Memo hit retains mounted children without expanding their slots.
        // Include its direct roots so a later parent hit checks their reads.
        let memo_roots = host
            .memos_prev
            .values()
            .flat_map(|memo| memo.descendant_ids.iter().copied())
            .filter(|&child| self.is_valid(child) && self.arena.get(child).parent == Some(id));
        for child_id in host
            .slots_prev
            .values()
            .flatten()
            .copied()
            .chain(memo_roots)
        {
            if !out.contains(&child_id) {
                out.push(child_id);
            }
        }
        out
    }

    fn component_subtree_needs_refresh(&self, id: ComponentId) -> bool {
        if !self.is_valid(id) {
            return false;
        }

        let entry = self.arena.get(id);
        if entry.self_dirty || entry.descendant_dirty {
            return true;
        }
        if entry.last_memo_key.is_none()
            || entry.cached_element.is_none()
            || !entry.component.memo_dependencies_match(&entry.memo_deps)
        {
            return true;
        }

        self.direct_child_ids(id)
            .into_iter()
            .any(|child_id| self.component_subtree_needs_refresh(child_id))
    }

    fn refresh_retained_children(
        &mut self,
        id: ComponentId,
        element: &mut Element,
        epoch: u32,
        viewport: Rect,
    ) -> bool {
        let mut replacements = FxHashMap::default();
        for child_id in self.direct_child_ids(id) {
            if !self.component_subtree_needs_refresh(child_id) {
                continue;
            }

            let replacement = self.expand_component_instance(child_id, epoch, viewport);
            replacements.insert(self.arena.get(child_id).scope, replacement);
        }

        element.replace_group_children_by_scope(&mut replacements);
        replacements.is_empty()
    }

    fn propagate_cached_replacement_to_ancestors(
        &mut self,
        id: ComponentId,
        replacement: &Element,
    ) -> (ScopeId, Element) {
        let mut current_id = id;
        let mut current_scope = self.arena.get(id).scope;
        let mut current_replacement = replacement.clone();

        while let Some(parent_id) = self.arena.get(current_id).parent {
            if !self.is_valid(parent_id) {
                break;
            }

            let Some(mut parent_cached) = self.arena.get(parent_id).cached_element.clone() else {
                // Non-memoized intermediate parent - skip it but keep walking
                // so memoized ancestors further up get their caches updated.
                current_id = parent_id;
                continue;
            };

            let mut replacement = Some(current_replacement.clone());
            if parent_cached.replace_group_child_by_scope(current_scope, &mut replacement) {
                current_scope = self.arena.get(parent_id).scope;
                current_id = parent_id;
                current_replacement = parent_cached.clone();
                self.arena.get_mut(parent_id).cached_element = Some(parent_cached);
            } else {
                // Scope not found in this cached snapshot; keep walking upward.
                current_id = parent_id;
                continue;
            }
        }

        (current_scope, current_replacement)
    }

    fn refresh_pending_dirty_flags(&mut self, mut current: Option<ComponentId>) {
        while let Some(id) = current {
            if !self.is_valid(id) {
                break;
            }

            let descendant_dirty = self.direct_child_ids(id).into_iter().any(|child_id| {
                if !self.is_valid(child_id) {
                    return false;
                }
                let entry = self.arena.get(child_id);
                entry.self_dirty || entry.descendant_dirty
            });

            current = {
                let entry = self.arena.get_mut(id);
                entry.descendant_dirty = descendant_dirty;
                entry.parent
            };
        }
    }

    fn expand_children(
        &mut self,
        host: &mut HostState,
        parent: Option<ComponentId>,
        path: &mut ContainerPath,
        children: Vec<Element>,
        epoch: u32,
        viewport: Rect,
    ) -> Vec<Element> {
        // Outermost bucket for this call. The per-child guards below shadow it while a child is
        // being expanded, so what lands here is this container's own bookkeeping.
        crate::probe_bucket!(crate::alloc_probe::EXPAND_CHILDREN_PLAN);

        let mut specs = Vec::new();
        for child in &children {
            if let ElementKind::Component(component) = &child.kind
                && component.state_key.is_none()
            {
                specs.push(ComponentSpec {
                    key: child.key.clone(),
                    type_id: component.type_id,
                });
            }
        }

        let plan = if specs.is_empty() {
            Vec::new()
        } else {
            reuse_plan(
                host.prev_ids(path),
                &specs,
                |id| self.arena.get(*id).key.clone(),
                |spec| spec.key.clone(),
                |id| self.is_valid(*id) && self.arena.get(*id).state_key.is_none(),
                |id, spec| self.arena.get(*id).type_id == spec.type_id,
            )
        };
        let mut plan_cursor = 0usize;

        let mut next_ids: Vec<ComponentId> = Vec::with_capacity(specs.len());
        let mut out: Vec<Element> = {
            crate::probe_bucket!(crate::alloc_probe::EXPAND_CHILDREN_OUT);
            Vec::with_capacity(children.len())
        };

        for (idx, child) in children.into_iter().enumerate() {
            let Element {
                key,
                automation_id,
                semantic_role,
                semantic_name,
                semantic_detail,
                semantic_selected,
                semantic_expanded,
                semantic_level,
                semantic_live,
                semantic_hidden,
                semantic_value_sensitive,
                focus_cursor,
                pointer_shape,
                host_drag,
                focus_group,
                pointer_focus,
                kind,
                layout,
                ..
            } = child;
            let metadata = ElementMetadata {
                automation_id,
                semantic_role,
                semantic_name,
                semantic_detail,
                semantic_selected,
                semantic_expanded,
                semantic_level,
                semantic_live,
                semantic_hidden,
                semantic_value_sensitive,
                focus_cursor,
                pointer_shape,
                host_drag,
                focus_group,
            };
            match kind {
                ElementKind::Component(component) => {
                    crate::probe_bucket!(crate::alloc_probe::EXPAND_COMPONENT);
                    // Reserve movable instances for their state keys. A replacement at
                    // the old slot must not take an instance before its new parent
                    // has been visited.
                    #[cfg(debug_assertions)]
                    if let Some(state_key) = component.state_key.as_ref()
                        && let Some(&existing_id) = self.state_key_index.get(state_key)
                        && self.is_valid(existing_id)
                        && self.arena.get(existing_id).epoch == epoch
                    {
                        crate::debug::internal_log!(
                            "Duplicate component_state_key {:?} detected; last-writer-wins",
                            state_key
                        );
                    }

                    let reuse = if let Some(state_key) = component.state_key.as_ref() {
                        self.state_key_index.get(state_key).copied().filter(|id| {
                            self.is_valid(*id) && self.arena.get(*id).type_id == component.type_id
                        })
                    } else {
                        let plan_reuse = plan.get(plan_cursor).copied().flatten();
                        plan_cursor += 1;
                        plan_reuse
                    };

                    let id = self.mount(&component, key.clone(), parent, reuse, epoch);
                    next_ids.push(id);

                    // Record any ancestor ThemeProvider override so scoped refreshes and
                    // updates resolve `provider_theme.unwrap_or(app_theme)`.
                    let provider_theme = self.theme_stack.last().cloned();
                    let entry = self.arena.get_mut(id);
                    entry.provider_theme = provider_theme;
                    entry.sync_theme(&self.env);

                    #[cfg(all(feature = "dev-reload", not(target_arch = "wasm32")))]
                    if let Some(reload) = &mut self.reload {
                        reload.mount(&mut self.arena, id, path, viewport);
                    }

                    // expand_component_instance runs init after any restoration.
                    // We don't handle the update from set_props here because expand_component_instance will call view()
                    // and we are already in a render cycle.

                    let expanded = self.expand_component_instance(id, epoch, viewport);
                    let scope = self.arena.get(id).scope;

                    out.push(metadata.rebuild(
                        key,
                        pointer_focus,
                        ElementKind::Group(Group {
                            scope,
                            movable: component.state_key.is_some(),
                            child: Box::new(expanded),
                        }),
                        layout,
                    ));
                }
                other => {
                    crate::probe_bucket!(crate::alloc_probe::EXPAND_ELEMENT);
                    out.push(self.expand_element(
                        host,
                        path,
                        ExpandElementParams {
                            parent,
                            key,
                            metadata,
                            pointer_focus,
                            layout,
                            kind: other,
                            index_in_parent: idx,
                            epoch,
                            viewport,
                        },
                    ));
                }
            }
        }

        // An absent path already means no components. finish_render retires
        // old slots, including those replaced with ordinary widgets.
        if !next_ids.is_empty() {
            host.set_next_ids(path, next_ids);
        }
        out
    }

    /// Expand exactly one child, without the `Vec` round trip a sibling list needs.
    ///
    /// Wrapper kinds - `Frame`, `MouseRegion`, `Animated`, `Center`, `Portal` and the rest - hold
    /// a single child, and routing it through [`Self::expand_children`] cost one `Vec` to pass it
    /// in and another to carry the result back, per wrapper per frame, for a list that can never
    /// hold more than one element. A `Component` child still takes the general path: its reuse
    /// plan and slot bookkeeping are defined over a sibling list.
    ///
    /// The caller has already pushed this wrapper's `PathSegment`, exactly as it would before
    /// calling `expand_children`.
    fn expand_single(
        &mut self,
        host: &mut HostState,
        parent: Option<ComponentId>,
        path: &mut ContainerPath,
        child: Element,
        epoch: u32,
        viewport: Rect,
    ) -> Element {
        if matches!(child.kind, ElementKind::Component(_)) {
            return self
                .expand_children(host, parent, path, vec![child], epoch, viewport)
                .pop()
                .expect("expanding one child yields one element");
        }

        let Element {
            key,
            automation_id,
            semantic_role,
            semantic_name,
            semantic_detail,
            semantic_selected,
            semantic_expanded,
            semantic_level,
            semantic_live,
            semantic_hidden,
            semantic_value_sensitive,
            focus_cursor,
            pointer_shape,
            host_drag,
            focus_group,
            pointer_focus,
            kind,
            layout,
            ..
        } = child;
        let metadata = ElementMetadata {
            automation_id,
            semantic_role,
            semantic_name,
            semantic_detail,
            semantic_selected,
            semantic_expanded,
            semantic_level,
            semantic_live,
            semantic_hidden,
            semantic_value_sensitive,
            focus_cursor,
            pointer_shape,
            host_drag,
            focus_group,
        };
        self.expand_element(
            host,
            path,
            ExpandElementParams {
                parent,
                key,
                metadata,
                pointer_focus,
                layout,
                kind,
                index_in_parent: 0,
                epoch,
                viewport,
            },
        )
    }

    /// Shared logic for container elements whose children live in a `Vec<Element>`
    /// (VStack, HStack, ScrollView, Canvas, ZStack).
    fn expand_vec_container(
        &mut self,
        host: &mut HostState,
        path: &mut ContainerPath,
        children: &mut Vec<Element>,
        params: ExpandVecContainerParams,
    ) {
        let ExpandVecContainerParams {
            parent,
            key,
            tag,
            index_in_parent,
            epoch,
            viewport,
        } = params;
        let seg = PathSegment {
            tag,
            id: segment_id(&key, index_in_parent),
        };
        path.push(seg);
        let taken = std::mem::take(children);
        *children = self.expand_children(host, parent, path, taken, epoch, viewport);
        path.pop();
    }

    fn alloc(&mut self) -> ComponentId {
        self.arena
            .alloc_with(ComponentEntry::empty, ComponentEntry::reset_for_reuse)
    }

    fn keep_mounted(&mut self, id: ComponentId, epoch: u32) {
        if self.is_valid(id) {
            self.arena.get_mut(id).epoch = epoch;
        }
    }

    /// A scroll-only frame can recycle rows without starting a full view
    /// epoch. Mark descendants of the replaced scopes for the usual sweep.
    /// Mount and memo retention renew the entries still present after expansion.
    pub(crate) fn prepare_row_refresh(&mut self, scopes: &[ScopeId]) -> u32 {
        let descendants: Vec<_> = self
            .arena
            .iter_active()
            .filter(|entry| {
                self.ancestor_scopes(entry.scope)
                    .any(|s| scopes.contains(&s))
            })
            .map(|entry| entry.id)
            .collect();
        for id in descendants {
            self.arena.get_mut(id).epoch = 0;
        }
        self.epoch
    }

    pub(crate) fn sweep(&mut self, current_epoch: u32) {
        let scope_to_id = &mut self.scope_to_id;
        let state_key_index = &mut self.state_key_index;
        let command_registry = self.env.command_registry.clone();
        let scroll = self.env.scroll.clone();
        self.arena.sweep(
            |entry| entry.epoch != current_epoch,
            |entry| {
                command_registry.unregister_scope(entry.scope);
                scroll.remove_scope(entry.scope);
                scope_to_id.remove(&entry.scope);
                if let Some(key) = &entry.state_key
                    && state_key_index.get(key) == Some(&entry.id)
                {
                    state_key_index.remove(key);
                }
                #[cfg(all(feature = "dev-reload", not(target_arch = "wasm32")))]
                if let Some(reload) = &mut self.reload {
                    reload.unmount(entry.id);
                }
                entry.reset_for_free();
            },
        );
    }
}

fn visit_component_scopes(element: &Element, visit: &mut impl FnMut(ScopeId)) {
    if let ElementKind::Group(group) = &element.kind {
        visit(group.scope);
    }
    for child in element.kind.children() {
        visit_component_scopes(child, visit);
    }
}

fn collect_component_ids_in_element(
    element: &Element,
    scope_to_id: &FxHashMap<ScopeId, ComponentId>,
) -> Vec<ComponentId> {
    let mut out = Vec::new();
    visit_component_scopes(element, &mut |scope| {
        if let Some(id) = scope_to_id.get(&scope).copied()
            && !out.contains(&id)
        {
            out.push(id);
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;
    use std::hash::{Hash, Hasher};
    use std::rc::Rc;

    use super::{
        ComponentId, ComponentRegistry, ComponentRegistryConfig, HostState, short_type_name,
    };
    use crate::app::context::SurfaceMode;
    use crate::app::input::command_registry::CommandRegistry;
    use crate::callback::{Dispatcher, ScopeId};
    use crate::core::component::{
        Component, Context, FocusContext, HoverContext, ScrollContext, Update,
    };
    use crate::core::runtime_env::RuntimeEnv;

    use crate::core::element::{Element, ElementKind, Key};
    use crate::style::{Color, Rect, Style, Theme};

    use crate::Memo;
    use crate::widgets::{ContextProvider, Text, ThemeProvider, VStack};

    #[test]
    fn short_type_name_strips_module_paths() {
        assert_eq!(short_type_name("Panel"), "Panel");
        assert_eq!(short_type_name("app::Panel"), "Panel");
        assert_eq!(
            short_type_name("app::Panel<alloc::string::String>"),
            "Panel<String>"
        );
        assert_eq!(
            short_type_name("a::b::Outer<a::c::Inner<alloc::vec::Vec<u8>>>"),
            "Outer<Inner<Vec<u8>>>"
        );
        assert_eq!(short_type_name("(app::A, core::B)"), "(A, B)");
        // Closures keep their opaque suffix; we only strip `::` segments.
        let closure = short_type_name("app::foo::{{closure}}");
        assert_eq!(closure, "{{closure}}");
    }

    fn new_registry() -> ComponentRegistry {
        let dispatcher = Dispatcher::new(|_, _| {});
        let (command_tx, _command_rx, _wake) = crate::callback::CommandTx::channel();
        let quit = Rc::new(Cell::new(false));
        let overlay_manager = Rc::new(RefCell::new(crate::overlay::OverlayManager::new()));

        ComponentRegistry::new(ComponentRegistryConfig {
            dispatcher,
            command_tx,
            env: RuntimeEnv {
                runtime_id: crate::core::component::RuntimeId::next(),
                command_registry: CommandRegistry::default(),
                quit,
                focus: Rc::new(FocusContext::default()),
                hover: Rc::new(HoverContext::default()),
                scroll: Rc::new(ScrollContext::default()),
                animations: Rc::new(crate::animation::AnimationRegistry::default()),
                overlay_manager,
                focus_request: Rc::new(RefCell::new(None)),
                mouse_capture: Rc::new(Cell::new(true)),
                pointer_mode: Rc::default(),
                modifier_key_reporting: Rc::new(Cell::new(false)),
                modifier_key_reporting_keeps_shift: Rc::new(Cell::new(true)),
                surface_mode: SurfaceMode::Fullscreen,
                transcript_history: Rc::new(RefCell::new(Vec::new())),
                pending_transcript_entries: Rc::new(RefCell::new(VecDeque::new())),
                clipboard: crate::clipboard::test_clipboard(),
                clipboard_config: Rc::new(RefCell::new(
                    crate::clipboard::ClipboardConfig::default(),
                )),
                clipboard_config_changed: Rc::new(Cell::new(false)),
                framework_keymap_request: Rc::default(),
                theme_request: Rc::default(),
                active_theme: Rc::new(RefCell::new(Theme::default())),
                active_theme_generation: Rc::new(Cell::new(1)),
                has_provider_theme: Rc::new(Cell::new(false)),
                effect_phase: Rc::new(Cell::new(0)),
                contexts: Default::default(),
                host_terminal_colors: Rc::new(Cell::new(None)),
                host_color_scheme: Rc::new(Cell::new(None)),
                host_terminal_color_generation: Rc::new(Cell::new(0)),
                host_terminal_color_refresh_requested: Rc::new(Cell::new(false)),
                host_cursor_style: Rc::new(Cell::new(None)),
                host_terminal_color_refresh_enabled: false,
                mouse_capture_generation: Rc::new(Cell::new(1)),
                memo_dependency_recorder: Rc::new(RefCell::new(None)),
                full_repaint: Rc::new(Cell::new(false)),
                title_request: Default::default(),
                announcement: Rc::default(),
                announcement_changed: Rc::default(),
                host_default_background: Default::default(),
                host: Default::default(),
                host_cell: Default::default(),
                host_surface_limit: Default::default(),
                #[cfg(feature = "native-render")]
                native_disabled: Default::default(),
                host_drag_and_drop: Default::default(),
                program_resume_host: Default::default(),
                devtools_request: Rc::new(RefCell::new(None)),
                #[cfg(feature = "devtools")]
                devtools_metrics: Rc::new(crate::core::runtime_env::DevToolsMetrics::default()),
                pending_ui_snapshot: Rc::default(),
                paint_observers: Rc::default(),
                #[cfg(feature = "terminal")]
                terminal_presentation_observers: Rc::default(),
                copy_feedback_request: Rc::new(RefCell::new(Vec::new())),
                command_chord_pending_since: Rc::new(Cell::new(None)),
                command_chord_prefix: Rc::default(),
                command_chord_reveal_delay: Rc::new(Cell::new(std::time::Duration::ZERO)),
                command_chord_cancel: Rc::new(Cell::new(false)),
                tooltip_closed_at: Rc::default(),
                tooltip_fading: Rc::default(),
                tooltip_opened_at: Rc::default(),
                cursor_trail: Rc::new(Cell::new(None)),
                cursor_trail_skip: Rc::new(Cell::new(false)),
                scroll_multiplier: Rc::new(Cell::new(crate::app::ScrollMultiplier::default())),
                clock: crate::core::runtime_env::SessionClock::new(
                    crate::automation::ClockMode::Controlled,
                ),
                activity: std::sync::Arc::new(crate::core::runtime_env::RuntimeActivity::default()),
                last_mouse: Rc::new(Cell::new(None)),
            },
        })
    }

    fn hash_value<T: Hash>(value: &T) -> u64 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        value.hash(&mut hasher);
        hasher.finish()
    }

    struct Counter;

    enum Msg {
        Inc,
    }

    impl Component for Counter {
        type Message = Msg;
        type Properties = u32;
        type State = u32;

        fn create_state(&self, _props: &Self::Properties) -> Self::State {
            0
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            Text::new(format!("{}:{}", ctx.props, ctx.state)).into()
        }

        fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
            match msg {
                Msg::Inc => {
                    ctx.state += 1;
                    Update::full()
                }
            }
        }
    }

    fn collect_texts(el: &Element, out: &mut Vec<String>) {
        match &el.kind {
            ElementKind::Text(t) => out.push(t.plain_content()),
            ElementKind::VStack(vs) => {
                for child in &vs.children {
                    collect_texts(child, out);
                }
            }
            ElementKind::Flow(flow) => {
                for child in &flow.children {
                    collect_texts(child, out);
                }
            }
            ElementKind::Group(group) => collect_texts(group.child.as_ref(), out),
            ElementKind::EffectScope(scope) => {
                if let Some(child) = scope.child.as_ref() {
                    collect_texts(child.as_ref(), out);
                }
            }
            _ => {}
        }
    }

    fn texts_in_order(el: &Element) -> Vec<String> {
        let mut out = Vec::new();
        collect_texts(el, &mut out);
        out
    }

    fn find_component_by_key(
        registry: &ComponentRegistry,
        key: &Key,
    ) -> Option<(ComponentId, ScopeId)> {
        registry
            .arena
            .iter_active()
            .find_map(|entry| (entry.key.as_ref() == Some(key)).then_some((entry.id, entry.scope)))
    }

    #[test]
    fn display_name_for_scope_returns_trimmed_name_after_mount() {
        let mut registry = new_registry();
        let mut host = HostState::default();
        let epoch = registry.begin_epoch();
        let root: Element = VStack::new()
            .child(crate::child::<Counter, _>(|| Counter, 1).key("named"))
            .into();
        let _ = registry.expand_in_host(&mut host, None, root, epoch, Rect::default());

        let key: Key = "named".into();
        let (id, scope) = find_component_by_key(&registry, &key).expect("mounted Counter");
        let display = registry
            .display_name_for_scope(scope)
            .expect("display name");
        assert_eq!(display.as_ref(), "Counter");
        assert!(
            registry
                .full_name_for_id(id)
                .expect("full name")
                .ends_with("Counter")
        );
    }

    #[test]
    fn deeply_wrapped_popup_component_expands_on_default_test_stack() {
        let mut registry = new_registry();
        let mut host = HostState::default();
        let mut root = crate::child::<Counter, _>(|| Counter, 1).key("deep-counter");
        // A rail row nests pointer, drag and layout wrappers before a popup introduces another
        // component. Keep this on the harness's default stack: increasing it hides the bug.
        for _ in 0..12 {
            root = crate::widgets::MouseRegion::new()
                .child(
                    crate::widgets::DragSource::new().child(
                        crate::widgets::Frame::new().child(
                            crate::widgets::Popover::new()
                                .open(true)
                                .trigger(crate::widgets::Text::new("row"))
                                .content(root),
                        ),
                    ),
                )
                .into();
        }
        for _ in 0..2 {
            let epoch = registry.begin_epoch();
            let expanded =
                registry.expand_in_host(&mut host, None, root.clone(), epoch, Rect::default());
            assert!(find_component_by_key(&registry, &Key::from("deep-counter")).is_some());
            drop(expanded);
        }
    }

    #[cfg(feature = "devtools")]
    #[test]
    fn take_memo_frame_stats_ranks_reasons_by_count() {
        use super::{
            MemoMissReason, record_memo_miss, set_frame_diagnostics_enabled, take_memo_frame_stats,
        };

        let _ = take_memo_frame_stats();
        set_frame_diagnostics_enabled(true);
        record_memo_miss(MemoMissReason::SelfDirty);
        record_memo_miss(MemoMissReason::SelfDirty);
        record_memo_miss(MemoMissReason::KeyChanged);
        set_frame_diagnostics_enabled(false);
        let stats = take_memo_frame_stats();
        assert_eq!(stats.misses, 3);
        assert_eq!(
            stats.reasons,
            vec![
                (MemoMissReason::SelfDirty, 2),
                (MemoMissReason::KeyChanged, 1),
            ]
        );
    }

    #[cfg(feature = "devtools")]
    #[test]
    fn record_memo_miss_skips_reason_bookkeeping_when_diagnostics_disabled() {
        use super::{
            MemoMissReason, record_memo_miss, set_frame_diagnostics_enabled, take_memo_frame_stats,
        };

        let _ = take_memo_frame_stats();
        set_frame_diagnostics_enabled(false);
        record_memo_miss(MemoMissReason::SelfDirty);
        record_memo_miss(MemoMissReason::KeyChanged);
        let stats = take_memo_frame_stats();
        assert_eq!(stats.misses, 2);
        assert!(stats.reasons.is_empty());
    }

    #[cfg(feature = "devtools")]
    #[test]
    fn classify_component_miss_orders_reasons() {
        use super::{MemoDependencyKind, MemoMissReason, MemoRetainFacts, classify_component_miss};

        let base = MemoRetainFacts {
            has_cache: true,
            self_dirty: false,
            key_matches: true,
        };
        assert_eq!(
            classify_component_miss(
                MemoRetainFacts {
                    has_cache: false,
                    ..base
                },
                None
            ),
            MemoMissReason::NoCache
        );
        assert_eq!(
            classify_component_miss(
                MemoRetainFacts {
                    self_dirty: true,
                    ..base
                },
                None
            ),
            MemoMissReason::SelfDirty
        );
        assert_eq!(
            classify_component_miss(
                MemoRetainFacts {
                    key_matches: false,
                    ..base
                },
                None
            ),
            MemoMissReason::KeyChanged
        );
        assert_eq!(
            classify_component_miss(base, Some(MemoDependencyKind::Focus)),
            MemoMissReason::DependencyChanged(MemoDependencyKind::Focus)
        );
    }

    #[cfg(feature = "devtools")]
    #[test]
    fn aggregate_view_timings_sums_per_scope_and_keeps_top_n() {
        use super::{ViewTimingSample, aggregate_view_timings};
        use std::sync::Arc;
        use std::time::Duration;

        let samples = vec![
            ViewTimingSample {
                miss: None,
                scope: ScopeId(2),
                name: Arc::from("A"),
                duration: Duration::from_micros(100),
            },
            ViewTimingSample {
                miss: None,
                scope: ScopeId(2),
                name: Arc::from("A"),
                duration: Duration::from_micros(50),
            },
            ViewTimingSample {
                miss: None,
                scope: ScopeId(3),
                name: Arc::from("B"),
                duration: Duration::from_micros(80),
            },
        ];
        let top = aggregate_view_timings(&samples, 1);
        assert_eq!(top.len(), 1);
        assert_eq!(top[0].name.as_ref(), "A");
        assert_eq!(top[0].calls, 2);
        assert_eq!(top[0].duration, Duration::from_micros(150));
    }

    #[test]
    fn keyed_children_keep_state_when_reordered() {
        let dispatcher = Dispatcher::new(|_, _| {});
        let (command_tx, _command_rx, _wake) = crate::callback::CommandTx::channel();
        let quit = Rc::new(Cell::new(false));
        let overlay_manager = Rc::new(RefCell::new(crate::overlay::OverlayManager::new()));

        let mut registry = ComponentRegistry::new(ComponentRegistryConfig {
            dispatcher,
            command_tx,
            env: RuntimeEnv {
                runtime_id: crate::core::component::RuntimeId::next(),
                command_registry: CommandRegistry::default(),
                quit,
                focus: Rc::new(FocusContext::default()),
                hover: Rc::new(HoverContext::default()),
                scroll: Rc::new(ScrollContext::default()),
                animations: Rc::new(crate::animation::AnimationRegistry::default()),
                overlay_manager,
                focus_request: Rc::new(RefCell::new(None)),
                mouse_capture: Rc::new(Cell::new(true)),
                pointer_mode: Rc::default(),
                modifier_key_reporting: Rc::new(Cell::new(false)),
                modifier_key_reporting_keeps_shift: Rc::new(Cell::new(true)),
                surface_mode: SurfaceMode::Fullscreen,
                transcript_history: Rc::new(RefCell::new(Vec::new())),
                pending_transcript_entries: Rc::new(RefCell::new(VecDeque::new())),
                clipboard: crate::clipboard::test_clipboard(),
                clipboard_config: Rc::new(RefCell::new(
                    crate::clipboard::ClipboardConfig::default(),
                )),
                clipboard_config_changed: Rc::new(Cell::new(false)),
                framework_keymap_request: Rc::default(),
                theme_request: Rc::default(),
                active_theme: Rc::new(RefCell::new(crate::style::Theme::default())),
                active_theme_generation: Rc::new(Cell::new(1)),
                has_provider_theme: Rc::new(Cell::new(false)),
                effect_phase: Rc::new(Cell::new(0)),
                contexts: Default::default(),
                host_terminal_colors: Rc::new(Cell::new(None)),
                host_color_scheme: Rc::new(Cell::new(None)),
                host_terminal_color_generation: Rc::new(Cell::new(0)),
                host_terminal_color_refresh_requested: Rc::new(Cell::new(false)),
                host_cursor_style: Rc::new(Cell::new(None)),
                host_terminal_color_refresh_enabled: false,
                mouse_capture_generation: Rc::new(Cell::new(1)),
                memo_dependency_recorder: Rc::new(RefCell::new(None)),
                full_repaint: Rc::new(Cell::new(false)),
                title_request: Default::default(),
                announcement: Rc::default(),
                announcement_changed: Rc::default(),
                host_default_background: Default::default(),
                host: Default::default(),
                host_cell: Default::default(),
                host_surface_limit: Default::default(),
                #[cfg(feature = "native-render")]
                native_disabled: Default::default(),
                host_drag_and_drop: Default::default(),
                program_resume_host: Default::default(),
                devtools_request: Rc::new(RefCell::new(None)),
                #[cfg(feature = "devtools")]
                devtools_metrics: Rc::new(crate::core::runtime_env::DevToolsMetrics::default()),
                pending_ui_snapshot: Rc::default(),
                paint_observers: Rc::default(),
                #[cfg(feature = "terminal")]
                terminal_presentation_observers: Rc::default(),
                copy_feedback_request: Rc::new(RefCell::new(Vec::new())),
                command_chord_pending_since: Rc::new(Cell::new(None)),
                command_chord_prefix: Rc::default(),
                command_chord_reveal_delay: Rc::new(Cell::new(std::time::Duration::ZERO)),
                command_chord_cancel: Rc::new(Cell::new(false)),
                tooltip_closed_at: Rc::default(),
                tooltip_fading: Rc::default(),
                tooltip_opened_at: Rc::default(),
                cursor_trail: Rc::new(Cell::new(None)),
                cursor_trail_skip: Rc::new(Cell::new(false)),
                scroll_multiplier: Rc::new(Cell::new(crate::app::ScrollMultiplier::default())),
                clock: crate::core::runtime_env::SessionClock::new(
                    crate::automation::ClockMode::Controlled,
                ),
                activity: std::sync::Arc::new(crate::core::runtime_env::RuntimeActivity::default()),
                last_mouse: Rc::new(Cell::new(None)),
            },
        });
        let mut host = HostState::default();

        let epoch1 = registry.begin_epoch();
        let root1: Element = VStack::new()
            .child(crate::child::<Counter, _>(|| Counter, 1).key("a"))
            .child(crate::child::<Counter, _>(|| Counter, 2).key("b"))
            .into();

        let expanded1 = registry.expand_in_host(&mut host, None, root1, epoch1, Rect::default());
        registry.sweep(epoch1);

        assert_eq!(texts_in_order(&expanded1), vec!["1:0", "2:0"]);

        let key_a: Key = "a".into();
        let (id_a1, scope_a) = find_component_by_key(&registry, &key_a)
            .expect("expected a mounted component with key 'a'");

        assert!(
            registry
                .update_by_scope(scope_a, Box::new(Msg::Inc))
                .expect("update should succeed")
                .is_dirty()
        );

        let epoch2 = registry.begin_epoch();
        let root2: Element = VStack::new()
            .child(crate::child::<Counter, _>(|| Counter, 2).key("b"))
            .child(crate::child::<Counter, _>(|| Counter, 1).key("a"))
            .into();

        let expanded2 = registry.expand_in_host(&mut host, None, root2, epoch2, Rect::default());
        registry.sweep(epoch2);

        let (id_a2, _) = find_component_by_key(&registry, &key_a)
            .expect("expected a mounted component with key 'a' after reorder");
        assert_eq!(id_a1, id_a2);

        assert_eq!(texts_in_order(&expanded2), vec!["2:0", "1:1"]);
    }

    #[test]
    fn state_keyed_component_survives_ancestor_reshaping() {
        let mut registry = new_registry();
        let mut host = HostState::default();

        // Render 1: state-keyed Counter sits directly inside a VStack.
        let epoch1 = registry.begin_epoch();
        let root1: Element = VStack::new()
            .child(crate::child::<Counter, _>(|| Counter, 1).component_state_key("modal"))
            .into();
        let expanded1 = registry.expand_in_host(&mut host, None, root1, epoch1, Rect::default());
        registry.sweep(epoch1);
        assert_eq!(texts_in_order(&expanded1), vec!["1:0"]);

        let state_key: Key = "modal".into();
        let id1 = registry
            .state_key_index
            .get(&state_key)
            .copied()
            .expect("state-keyed component should be registered");
        let scope1 = registry.arena.get(id1).scope;

        // Bump the component's state so we can observe whether it survives.
        assert!(
            registry
                .update_by_scope(scope1, Box::new(Msg::Inc))
                .expect("update should succeed")
                .is_dirty()
        );

        // Move under another parent and put an ordinary Counter in the old
        // slot. Positional reuse must leave the moved instance alone.
        let epoch2 = registry.begin_epoch();
        let root2: Element = VStack::new()
            .child(crate::child::<Counter, _>(|| Counter, 2))
            .child(
                VStack::new()
                    .child(crate::child::<Counter, _>(|| Counter, 1).component_state_key("modal")),
            )
            .into();
        let expanded2 = registry.expand_in_host(&mut host, None, root2, epoch2, Rect::default());
        registry.sweep(epoch2);

        assert_eq!(
            texts_in_order(&expanded2),
            vec!["2:0", "1:1"],
            "state-keyed component should preserve its state across ancestor reshaping",
        );

        let id2 = registry
            .state_key_index
            .get(&state_key)
            .copied()
            .expect("state-keyed component should still be registered");
        assert_eq!(
            id1, id2,
            "state-keyed component should reuse the same ComponentId",
        );

        // A different key in the exact same slot starts a new instance.
        let epoch3 = registry.begin_epoch();
        let root3: Element = VStack::new()
            .child(crate::child::<Counter, _>(|| Counter, 2))
            .child(
                VStack::new()
                    .child(crate::child::<Counter, _>(|| Counter, 1).component_state_key("new")),
            )
            .into();
        let expanded3 = registry.expand_in_host(&mut host, None, root3, epoch3, Rect::default());
        registry.sweep(epoch3);
        assert_eq!(texts_in_order(&expanded3), vec!["2:0", "1:0"]);
    }

    #[test]
    fn state_keyed_component_unregistered_when_removed() {
        let mut registry = new_registry();
        let mut host = HostState::default();

        let epoch1 = registry.begin_epoch();
        let root1: Element = VStack::new()
            .child(crate::child::<Counter, _>(|| Counter, 1).component_state_key("gone"))
            .into();
        let _ = registry.expand_in_host(&mut host, None, root1, epoch1, Rect::default());
        registry.sweep(epoch1);

        let state_key: Key = "gone".into();
        assert!(registry.state_key_index.contains_key(&state_key));

        // Render 2: component is no longer in the tree. After sweep, the
        // index entry should be dropped.
        let epoch2 = registry.begin_epoch();
        let root2: Element = VStack::new().into();
        let _ = registry.expand_in_host(&mut host, None, root2, epoch2, Rect::default());
        registry.sweep(epoch2);

        assert!(
            !registry.state_key_index.contains_key(&state_key),
            "state key should be pruned once the component is unmounted",
        );
    }

    struct Parent;

    impl Component for Parent {
        type Message = ();
        type Properties = u32;
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn view(&self, ctx: &Context<Self>) -> Element {
            crate::child::<Counter, _>(|| Counter, ctx.props).key("leaf")
        }

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }
    }

    fn find_component_by_parent_and_key(
        registry: &ComponentRegistry,
        parent: ComponentId,
        key: &Key,
    ) -> Option<(ComponentId, ScopeId)> {
        registry.arena.iter_active().find_map(|entry| {
            (entry.parent == Some(parent) && entry.key.as_ref() == Some(key))
                .then_some((entry.id, entry.scope))
        })
    }

    #[test]
    fn nested_components_are_scoped_per_parent() {
        let dispatcher = Dispatcher::new(|_, _| {});
        let (command_tx, _command_rx, _wake) = crate::callback::CommandTx::channel();
        let quit = Rc::new(Cell::new(false));
        let overlay_manager = Rc::new(RefCell::new(crate::overlay::OverlayManager::new()));

        let mut registry = ComponentRegistry::new(ComponentRegistryConfig {
            dispatcher,
            command_tx,
            env: RuntimeEnv {
                runtime_id: crate::core::component::RuntimeId::next(),
                command_registry: CommandRegistry::default(),
                quit,
                focus: Rc::new(FocusContext::default()),
                hover: Rc::new(HoverContext::default()),
                scroll: Rc::new(ScrollContext::default()),
                animations: Rc::new(crate::animation::AnimationRegistry::default()),
                overlay_manager,
                focus_request: Rc::new(RefCell::new(None)),
                mouse_capture: Rc::new(Cell::new(true)),
                pointer_mode: Rc::default(),
                modifier_key_reporting: Rc::new(Cell::new(false)),
                modifier_key_reporting_keeps_shift: Rc::new(Cell::new(true)),
                surface_mode: SurfaceMode::Fullscreen,
                transcript_history: Rc::new(RefCell::new(Vec::new())),
                pending_transcript_entries: Rc::new(RefCell::new(VecDeque::new())),
                clipboard: crate::clipboard::test_clipboard(),
                clipboard_config: Rc::new(RefCell::new(
                    crate::clipboard::ClipboardConfig::default(),
                )),
                clipboard_config_changed: Rc::new(Cell::new(false)),
                framework_keymap_request: Rc::default(),
                theme_request: Rc::default(),
                active_theme: Rc::new(RefCell::new(crate::style::Theme::default())),
                active_theme_generation: Rc::new(Cell::new(1)),
                has_provider_theme: Rc::new(Cell::new(false)),
                effect_phase: Rc::new(Cell::new(0)),
                contexts: Default::default(),
                host_terminal_colors: Rc::new(Cell::new(None)),
                host_color_scheme: Rc::new(Cell::new(None)),
                host_terminal_color_generation: Rc::new(Cell::new(0)),
                host_terminal_color_refresh_requested: Rc::new(Cell::new(false)),
                host_cursor_style: Rc::new(Cell::new(None)),
                host_terminal_color_refresh_enabled: false,
                mouse_capture_generation: Rc::new(Cell::new(1)),
                memo_dependency_recorder: Rc::new(RefCell::new(None)),
                full_repaint: Rc::new(Cell::new(false)),
                title_request: Default::default(),
                announcement: Rc::default(),
                announcement_changed: Rc::default(),
                host_default_background: Default::default(),
                host: Default::default(),
                host_cell: Default::default(),
                host_surface_limit: Default::default(),
                #[cfg(feature = "native-render")]
                native_disabled: Default::default(),
                host_drag_and_drop: Default::default(),
                program_resume_host: Default::default(),
                devtools_request: Rc::new(RefCell::new(None)),
                #[cfg(feature = "devtools")]
                devtools_metrics: Rc::new(crate::core::runtime_env::DevToolsMetrics::default()),
                pending_ui_snapshot: Rc::default(),
                paint_observers: Rc::default(),
                #[cfg(feature = "terminal")]
                terminal_presentation_observers: Rc::default(),
                copy_feedback_request: Rc::new(RefCell::new(Vec::new())),
                command_chord_pending_since: Rc::new(Cell::new(None)),
                command_chord_prefix: Rc::default(),
                command_chord_reveal_delay: Rc::new(Cell::new(std::time::Duration::ZERO)),
                command_chord_cancel: Rc::new(Cell::new(false)),
                tooltip_closed_at: Rc::default(),
                tooltip_fading: Rc::default(),
                tooltip_opened_at: Rc::default(),
                cursor_trail: Rc::new(Cell::new(None)),
                cursor_trail_skip: Rc::new(Cell::new(false)),
                scroll_multiplier: Rc::new(Cell::new(crate::app::ScrollMultiplier::default())),
                clock: crate::core::runtime_env::SessionClock::new(
                    crate::automation::ClockMode::Controlled,
                ),
                activity: std::sync::Arc::new(crate::core::runtime_env::RuntimeActivity::default()),
                last_mouse: Rc::new(Cell::new(None)),
            },
        });
        let mut host = HostState::default();

        let epoch1 = registry.begin_epoch();
        let root1: Element = VStack::new()
            .child(crate::child::<Parent, _>(|| Parent, 1).key("p1"))
            .child(crate::child::<Parent, _>(|| Parent, 2).key("p2"))
            .into();

        let expanded1 = registry.expand_in_host(&mut host, None, root1, epoch1, Rect::default());
        registry.sweep(epoch1);

        assert_eq!(texts_in_order(&expanded1), vec!["1:0", "2:0"]);

        let key_p1: Key = "p1".into();
        let key_leaf: Key = "leaf".into();

        let (p1_id1, _) = find_component_by_key(&registry, &key_p1)
            .expect("expected a mounted parent component with key 'p1'");
        let (leaf1_id1, leaf1_scope) =
            find_component_by_parent_and_key(&registry, p1_id1, &key_leaf)
                .expect("expected a mounted leaf component under 'p1'");

        assert!(
            registry
                .update_by_scope(leaf1_scope, Box::new(Msg::Inc))
                .expect("leaf update should succeed")
                .is_dirty()
        );

        let epoch2 = registry.begin_epoch();
        let root2: Element = VStack::new()
            .child(crate::child::<Parent, _>(|| Parent, 2).key("p2"))
            .child(crate::child::<Parent, _>(|| Parent, 1).key("p1"))
            .into();

        let expanded2 = registry.expand_in_host(&mut host, None, root2, epoch2, Rect::default());
        registry.sweep(epoch2);

        assert_eq!(texts_in_order(&expanded2), vec!["2:0", "1:1"]);

        let (p1_id2, _) = find_component_by_key(&registry, &key_p1)
            .expect("expected a mounted parent component with key 'p1' after reorder");
        assert_eq!(p1_id1, p1_id2);

        let (leaf1_id2, _) = find_component_by_parent_and_key(&registry, p1_id2, &key_leaf)
            .expect("expected a mounted leaf component under 'p1' after reorder");
        assert_eq!(leaf1_id1, leaf1_id2);
    }

    fn first_text_fg(element: &Element) -> Option<Color> {
        match &element.kind {
            ElementKind::Text(text) => text.style.fg.map(crate::style::Paint::color),
            ElementKind::Group(group) => first_text_fg(group.child.as_ref()),
            ElementKind::VStack(stack) => stack.children.iter().find_map(first_text_fg),
            ElementKind::Flow(flow) => flow.children.iter().find_map(first_text_fg),
            ElementKind::ThemeProvider(tp) => first_text_fg(&tp.child),
            ElementKind::ContextProvider(cp) => first_text_fg(&cp.child),
            _ => None,
        }
    }

    #[derive(Clone)]
    struct MemoLabel {
        view_count: Rc<Cell<usize>>,
    }

    impl Component for MemoLabel {
        type Message = ();
        type Properties = &'static str;
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn memo_key(&self, props: &Self::Properties, _ctx: &Context<Self>) -> Option<u64> {
            Some(hash_value(props))
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            self.view_count.set(self.view_count.get() + 1);
            Text::new(ctx.props).into()
        }

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }
    }

    #[derive(Clone)]
    struct MemoCounterChild {
        view_count: Rc<Cell<usize>>,
    }

    impl Component for MemoCounterChild {
        type Message = Msg;
        type Properties = ();
        type State = u32;

        fn create_state(&self, _props: &Self::Properties) -> Self::State {
            0
        }

        fn memo_key(&self, _props: &Self::Properties, ctx: &Context<Self>) -> Option<u64> {
            Some(ctx.state as u64)
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            self.view_count.set(self.view_count.get() + 1);
            Text::new(format!("child:{}", ctx.state)).into()
        }

        fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
            match msg {
                Msg::Inc => {
                    ctx.state += 1;
                    Update::full()
                }
            }
        }
    }

    #[derive(Clone)]
    struct MemoParentWithChild {
        parent_view_count: Rc<Cell<usize>>,
        child_view_count: Rc<Cell<usize>>,
    }

    impl Component for MemoParentWithChild {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn memo_key(&self, _props: &Self::Properties, _ctx: &Context<Self>) -> Option<u64> {
            Some(1)
        }

        fn view(&self, _ctx: &Context<Self>) -> Element {
            self.parent_view_count.set(self.parent_view_count.get() + 1);
            crate::child(
                {
                    let child_view_count = Rc::clone(&self.child_view_count);
                    move || MemoCounterChild {
                        view_count: Rc::clone(&child_view_count),
                    }
                },
                (),
            )
            .key("memo-child")
        }

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }
    }

    #[derive(Clone)]
    struct ThemeAwareMemoLabel {
        view_count: Rc<Cell<usize>>,
    }

    impl Component for ThemeAwareMemoLabel {
        type Message = ();
        type Properties = &'static str;
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn memo_key(&self, props: &Self::Properties, _ctx: &Context<Self>) -> Option<u64> {
            Some(hash_value(props))
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            self.view_count.set(self.view_count.get() + 1);
            let style = Style::new().fg(ctx.theme().primary.fg.unwrap_or(Color::White.into()));
            Text::new(ctx.props).style(style).into()
        }

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }
    }

    struct U32ContextLabel;

    impl Component for U32ContextLabel {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn view(&self, ctx: &Context<Self>) -> Element {
            let value = ctx.use_context::<u32>().unwrap_or(0);
            Text::new(format!("u32:{value}")).into()
        }

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }
    }

    struct MultiContextLabel;

    impl Component for MultiContextLabel {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn view(&self, ctx: &Context<Self>) -> Element {
            let count = ctx.use_context::<u32>().unwrap_or_default();
            let compact = ctx.use_context::<bool>().unwrap_or(false);
            let title = ctx
                .use_context::<String>()
                .unwrap_or_else(|| "untitled".to_string());
            Text::new(format!("multi:{title}:{count}:{compact}")).into()
        }

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }
    }

    #[derive(Clone)]
    struct ContextAwareMemo {
        view_count: Rc<Cell<usize>>,
    }

    impl Component for ContextAwareMemo {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn memo_key(&self, _props: &Self::Properties, _ctx: &Context<Self>) -> Option<u64> {
            Some(1)
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            self.view_count.set(self.view_count.get() + 1);
            let value = ctx.use_context::<u32>().unwrap_or_default();
            Text::new(format!("ctx-memo:{value}")).into()
        }

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }
    }

    #[derive(Clone)]
    struct ContextBlindMemo {
        view_count: Rc<Cell<usize>>,
    }

    impl Component for ContextBlindMemo {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn memo_key(&self, _props: &Self::Properties, _ctx: &Context<Self>) -> Option<u64> {
            Some(1)
        }

        fn view(&self, _ctx: &Context<Self>) -> Element {
            self.view_count.set(self.view_count.get() + 1);
            Text::new("ctx-blind").into()
        }

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }
    }

    #[derive(Clone, PartialEq)]
    struct Inbox {
        count: usize,
        muted: bool,
        title: &'static str,
    }

    #[derive(Clone, Default)]
    struct Badge {
        views: Rc<Cell<usize>>,
        projections: Rc<Cell<usize>>,
    }

    impl Component for Badge {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _: &()) {}

        fn memo_key(&self, _: &(), _: &Context<Self>) -> Option<u64> {
            Some(1)
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            self.views.set(self.views.get() + 1);
            let projections = self.projections.clone();
            let unread = ctx.select_context(move |inbox: &Inbox| {
                projections.set(projections.get() + 1);
                inbox.count > 0
            });
            let muted = ctx.select_context(|inbox: &Inbox| inbox.muted);
            Text::new(match (unread, muted) {
                (Some(unread), Some(muted)) => format!("{unread}:{muted}"),
                _ => "absent".to_owned(),
            })
            .into()
        }

        fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
            Update::full()
        }
    }

    #[derive(Clone, Default)]
    struct BadgeParent {
        views: Rc<Cell<usize>>,
        badge: Badge,
        cache_child: bool,
    }

    impl Component for BadgeParent {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _: &()) {}

        fn memo_key(&self, _: &(), _: &Context<Self>) -> Option<u64> {
            Some(1)
        }

        fn view(&self, _: &Context<Self>) -> Element {
            self.views.set(self.views.get() + 1);
            let badge = self.badge.clone();
            let build = move || {
                let badge = badge.clone();
                crate::child(move || badge.clone(), ()).key("badge")
            };
            if self.cache_child {
                crate::Memo::new(0).build(build)
            } else {
                build()
            }
        }

        fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
            Update::full()
        }
    }

    #[test]
    fn context_selections_reach_retained_descendants_and_scoped_refreshes() {
        let mut registry = new_registry();
        let mut host = HostState::default();
        let parent = BadgeParent {
            cache_child: true,
            ..Default::default()
        };
        let mut render = |count, muted, title| {
            let mount = parent.clone();
            let root = ContextProvider::new(Inbox {
                count,
                muted,
                title,
            })
            .child(crate::child(move || mount.clone(), ()).key("parent"));
            let epoch = registry.begin_epoch();
            let expanded =
                registry.expand_in_host(&mut host, None, root.into(), epoch, Rect::default());
            registry.sweep(epoch);
            texts_in_order(&expanded)
        };
        assert_eq!(render(1, false, "a"), ["true:false"]);
        assert_eq!(render(2, false, "b"), ["true:false"]);
        assert_eq!(render(2, false, "b"), ["true:false"]);
        assert_eq!(parent.badge.views.get(), 1);
        assert_eq!(parent.badge.projections.get(), 2);

        assert_eq!(render(2, true, "b"), ["true:true"]);
        assert_eq!(render(0, true, "b"), ["false:true"]);
        assert_eq!(parent.badge.views.get(), 3);
        assert_eq!(parent.views.get(), 1);

        for key in ["parent", "badge"] {
            let (_, scope) = find_component_by_key(&registry, &Key::from(key)).unwrap();
            registry.update_by_scope(scope, Box::new(())).unwrap();
            let fresh = registry
                .refresh_scope_in_place(scope, Rect::default())
                .unwrap();
            assert_eq!(texts_in_order(&fresh.expanded), ["false:true"]);
        }
        assert_eq!(parent.views.get(), 2);
        assert_eq!(parent.badge.views.get(), 4);

        let mount = parent.clone();
        let root = ContextProvider::new(Inbox {
            count: 1,
            muted: false,
            title: "c",
        })
        .child(crate::child(move || mount.clone(), ()).key("parent"));
        let epoch = registry.begin_epoch();
        let fresh = registry.expand_in_host(&mut host, None, root.into(), epoch, Rect::default());
        registry.sweep(epoch);
        assert_eq!(texts_in_order(&fresh), ["true:false"]);
        assert_eq!(parent.views.get(), 2);
    }

    #[test]
    fn context_selection_follows_nearest_provider_through_replacement_and_removal() {
        let mut registry = new_registry();
        let mut host = HostState::default();
        let parent = BadgeParent::default();
        let mount = || {
            let instance = parent.clone();
            crate::child(move || instance.clone(), ()).component_state_key("inbox")
        };
        let mut render = |root: Element| {
            let epoch = registry.begin_epoch();
            let expanded = registry.expand_in_host(&mut host, None, root, epoch, Rect::default());
            registry.sweep(epoch);
            texts_in_order(&expanded)
        };
        let inbox = |count| Inbox {
            count,
            muted: false,
            title: "title",
        };
        assert_eq!(render(mount()), ["absent"]);
        let shadowed = |count| {
            ContextProvider::new(inbox(count))
                .child(ContextProvider::new(inbox(0)).child(mount()))
                .into()
        };
        assert_eq!(render(shadowed(1)), ["false:false"]);
        assert_eq!(render(shadowed(0)), ["false:false"]);
        assert_eq!(parent.badge.views.get(), 2);
        assert_eq!(
            render(
                ContextProvider::new(inbox(1))
                    .child(ContextProvider::new(1u32).child(mount()))
                    .into()
            ),
            ["true:false"]
        );
        assert_eq!(render(mount()), ["absent"]);
        assert_eq!(parent.views.get(), 1);
        assert_eq!(parent.badge.views.get(), 4);

        render(Text::new("gone").into());
        assert_eq!(Rc::strong_count(&parent.badge.projections), 1);
    }

    #[test]
    fn context_provider_makes_typed_value_visible_to_descendants() {
        let mut registry = new_registry();
        let mut host = HostState::default();

        let epoch = registry.begin_epoch();
        let root: Element = ContextProvider::new(42u32)
            .child(crate::child::<U32ContextLabel, _>(|| U32ContextLabel, ()))
            .into();
        let expanded = registry.expand_in_host(&mut host, None, root, epoch, Rect::default());
        registry.sweep(epoch);

        assert_eq!(texts_in_order(&expanded), vec!["u32:42"]);
    }

    #[test]
    fn nearest_context_provider_shadows_outer_provider() {
        let mut registry = new_registry();
        let mut host = HostState::default();

        let epoch = registry.begin_epoch();
        let root: Element = ContextProvider::new(1u32)
            .child(
                VStack::new()
                    .child(crate::child::<U32ContextLabel, _>(|| U32ContextLabel, ()))
                    .child(
                        ContextProvider::new(9u32)
                            .child(crate::child::<U32ContextLabel, _>(|| U32ContextLabel, ())),
                    ),
            )
            .into();
        let expanded = registry.expand_in_host(&mut host, None, root, epoch, Rect::default());
        registry.sweep(epoch);

        assert_eq!(texts_in_order(&expanded), vec!["u32:1", "u32:9"]);
    }

    #[test]
    fn context_dependencies_invalidate_memoized_component_when_value_changes() {
        let mut registry = new_registry();
        let mut host = HostState::default();
        let view_count = Rc::new(Cell::new(0));

        let epoch1 = registry.begin_epoch();
        let root1: Element = ContextProvider::new(3u32)
            .child(
                crate::child(
                    {
                        let view_count = Rc::clone(&view_count);
                        move || ContextAwareMemo {
                            view_count: Rc::clone(&view_count),
                        }
                    },
                    (),
                )
                .key("ctx-aware"),
            )
            .into();
        let expanded1 = registry.expand_in_host(&mut host, None, root1, epoch1, Rect::default());
        registry.sweep(epoch1);

        let epoch2 = registry.begin_epoch();
        let root2: Element = ContextProvider::new(7u32)
            .child(
                crate::child(
                    {
                        let view_count = Rc::clone(&view_count);
                        move || ContextAwareMemo {
                            view_count: Rc::clone(&view_count),
                        }
                    },
                    (),
                )
                .key("ctx-aware"),
            )
            .into();
        let expanded2 = registry.expand_in_host(&mut host, None, root2, epoch2, Rect::default());
        registry.sweep(epoch2);

        assert_eq!(view_count.get(), 2);
        assert_eq!(texts_in_order(&expanded1), vec!["ctx-memo:3"]);
        assert_eq!(texts_in_order(&expanded2), vec!["ctx-memo:7"]);
    }

    #[test]
    fn memoized_component_without_context_dependency_is_retained() {
        let mut registry = new_registry();
        let mut host = HostState::default();
        let view_count = Rc::new(Cell::new(0));

        let epoch1 = registry.begin_epoch();
        let root1: Element = ContextProvider::new(10u32)
            .child(
                crate::child(
                    {
                        let view_count = Rc::clone(&view_count);
                        move || ContextBlindMemo {
                            view_count: Rc::clone(&view_count),
                        }
                    },
                    (),
                )
                .key("ctx-blind"),
            )
            .into();
        registry.expand_in_host(&mut host, None, root1, epoch1, Rect::default());
        registry.sweep(epoch1);

        let epoch2 = registry.begin_epoch();
        let root2: Element = ContextProvider::new(99u32)
            .child(
                crate::child(
                    {
                        let view_count = Rc::clone(&view_count);
                        move || ContextBlindMemo {
                            view_count: Rc::clone(&view_count),
                        }
                    },
                    (),
                )
                .key("ctx-blind"),
            )
            .into();
        let expanded2 = registry.expand_in_host(&mut host, None, root2, epoch2, Rect::default());
        registry.sweep(epoch2);

        assert_eq!(view_count.get(), 1);
        assert_eq!(texts_in_order(&expanded2), vec!["ctx-blind"]);
    }

    #[test]
    fn multiple_context_types_are_available_simultaneously() {
        let mut registry = new_registry();
        let mut host = HostState::default();

        let epoch = registry.begin_epoch();
        let root: Element =
            ContextProvider::new("workspace".to_string())
                .child(
                    ContextProvider::new(8u32).child(ContextProvider::new(true).child(
                        crate::child::<MultiContextLabel, _>(|| MultiContextLabel, ()),
                    )),
                )
                .into();
        let expanded = registry.expand_in_host(&mut host, None, root, epoch, Rect::default());
        registry.sweep(epoch);

        assert_eq!(texts_in_order(&expanded), vec!["multi:workspace:8:true"]);
    }

    #[test]
    fn memoized_component_reuses_cached_view_when_inputs_match() {
        let mut registry = new_registry();
        let mut host = HostState::default();
        let view_count = Rc::new(Cell::new(0));

        let epoch1 = registry.begin_epoch();
        let root1: Element = crate::child(
            {
                let view_count = Rc::clone(&view_count);
                move || MemoLabel {
                    view_count: Rc::clone(&view_count),
                }
            },
            "memo",
        )
        .key("memo-root");
        let expanded1 = registry.expand_in_host(&mut host, None, root1, epoch1, Rect::default());
        registry.sweep(epoch1);

        let epoch2 = registry.begin_epoch();
        let root2: Element = crate::child(
            {
                let view_count = Rc::clone(&view_count);
                move || MemoLabel {
                    view_count: Rc::clone(&view_count),
                }
            },
            "memo",
        )
        .key("memo-root");
        let expanded2 = registry.expand_in_host(&mut host, None, root2, epoch2, Rect::default());
        registry.sweep(epoch2);

        assert_eq!(view_count.get(), 1);
        assert_eq!(texts_in_order(&expanded1), vec!["memo"]);
        assert_eq!(texts_in_order(&expanded2), vec!["memo"]);
    }

    #[test]
    fn memo_element_hit_skips_builder_execution() {
        let mut registry = new_registry();
        let mut host = HostState::default();
        let build_count = Rc::new(Cell::new(0));

        let build_root = |build_count: Rc<Cell<usize>>| {
            Memo::new(11).build(move || {
                build_count.set(build_count.get() + 1);
                Text::new("memo-hit")
            })
        };

        let epoch1 = registry.begin_epoch();
        let root1: Element = build_root(Rc::clone(&build_count));
        let expanded1 = registry.expand_in_host(&mut host, None, root1, epoch1, Rect::default());
        registry.sweep(epoch1);

        let epoch2 = registry.begin_epoch();
        let root2: Element = build_root(Rc::clone(&build_count));
        let expanded2 = registry.expand_in_host(&mut host, None, root2, epoch2, Rect::default());
        registry.sweep(epoch2);

        assert_eq!(build_count.get(), 1);
        assert_eq!(texts_in_order(&expanded1), vec!["memo-hit"]);
        assert_eq!(texts_in_order(&expanded2), vec!["memo-hit"]);
    }

    #[test]
    fn memo_element_miss_rebuilds_subtree() {
        let mut registry = new_registry();
        let mut host = HostState::default();
        let build_count = Rc::new(Cell::new(0));

        let build_root = |deps_hash: u64, build_count: Rc<Cell<usize>>| {
            Memo::new(deps_hash).build(move || {
                build_count.set(build_count.get() + 1);
                Text::new("memo-miss")
            })
        };

        let epoch1 = registry.begin_epoch();
        let root1: Element = build_root(11, Rc::clone(&build_count));
        registry.expand_in_host(&mut host, None, root1, epoch1, Rect::default());
        registry.sweep(epoch1);

        let epoch2 = registry.begin_epoch();
        let root2: Element = build_root(22, Rc::clone(&build_count));
        registry.expand_in_host(&mut host, None, root2, epoch2, Rect::default());
        registry.sweep(epoch2);

        assert_eq!(build_count.get(), 2);
    }

    #[test]
    fn memo_element_refreshes_dirty_descendant_component_without_rebuild() {
        let mut registry = new_registry();
        let mut host = HostState::default();
        let build_count = Rc::new(Cell::new(0));
        let child_view_count = Rc::new(Cell::new(0));

        let build_root = |build_count: Rc<Cell<usize>>, child_view_count: Rc<Cell<usize>>| {
            Memo::new(77).build(move || {
                build_count.set(build_count.get() + 1);
                crate::child(
                    {
                        let child_view_count = Rc::clone(&child_view_count);
                        move || MemoCounterChild {
                            view_count: Rc::clone(&child_view_count),
                        }
                    },
                    (),
                )
                .key("memo-node-child")
            })
        };

        let epoch1 = registry.begin_epoch();
        let root1: Element = build_root(Rc::clone(&build_count), Rc::clone(&child_view_count));
        let expanded1 = registry.expand_in_host(&mut host, None, root1, epoch1, Rect::default());
        registry.sweep(epoch1);

        let child_scope = find_component_by_key(&registry, &Key::from("memo-node-child"))
            .expect("expected mounted memo child")
            .1;
        assert!(
            registry
                .update_by_scope(child_scope, Box::new(Msg::Inc))
                .expect("child update should succeed")
                .is_dirty()
        );

        let epoch2 = registry.begin_epoch();
        let root2: Element = build_root(Rc::clone(&build_count), Rc::clone(&child_view_count));
        let expanded2 = registry.expand_in_host(&mut host, None, root2, epoch2, Rect::default());
        registry.sweep(epoch2);

        assert!(registry.is_mounted_scope(child_scope));
        assert_eq!(build_count.get(), 1);
        assert_eq!(child_view_count.get(), 2);
        assert_eq!(texts_in_order(&expanded1), vec!["child:0"]);
        assert_eq!(texts_in_order(&expanded2), vec!["child:1"]);
    }

    #[test]
    fn memoized_parent_refreshes_dirty_child_without_rerendering_parent() {
        let mut registry = new_registry();
        let mut host = HostState::default();
        let parent_view_count = Rc::new(Cell::new(0));
        let child_view_count = Rc::new(Cell::new(0));

        let epoch1 = registry.begin_epoch();
        let root1: Element = crate::child(
            {
                let parent_view_count = Rc::clone(&parent_view_count);
                let child_view_count = Rc::clone(&child_view_count);
                move || MemoParentWithChild {
                    parent_view_count: Rc::clone(&parent_view_count),
                    child_view_count: Rc::clone(&child_view_count),
                }
            },
            (),
        )
        .key("memo-parent");
        let expanded1 = registry.expand_in_host(&mut host, None, root1, epoch1, Rect::default());
        registry.sweep(epoch1);

        let child_scope = find_component_by_key(&registry, &Key::from("memo-child"))
            .expect("expected mounted child")
            .1;
        assert!(
            registry
                .update_by_scope(child_scope, Box::new(Msg::Inc))
                .expect("child update should succeed")
                .is_dirty()
        );

        let epoch2 = registry.begin_epoch();
        let root2: Element = crate::child(
            {
                let parent_view_count = Rc::clone(&parent_view_count);
                let child_view_count = Rc::clone(&child_view_count);
                move || MemoParentWithChild {
                    parent_view_count: Rc::clone(&parent_view_count),
                    child_view_count: Rc::clone(&child_view_count),
                }
            },
            (),
        )
        .key("memo-parent");
        let expanded2 = registry.expand_in_host(&mut host, None, root2, epoch2, Rect::default());
        registry.sweep(epoch2);

        assert_eq!(parent_view_count.get(), 1);
        assert_eq!(child_view_count.get(), 2);
        assert_eq!(texts_in_order(&expanded1), vec!["child:0"]);
        assert_eq!(texts_in_order(&expanded2), vec!["child:1"]);
    }

    #[test]
    fn refresh_scope_in_place_updates_memoized_ancestor_cache() {
        let mut registry = new_registry();
        let mut host = HostState::default();
        let parent_view_count = Rc::new(Cell::new(0));
        let child_view_count = Rc::new(Cell::new(0));

        let epoch1 = registry.begin_epoch();
        let root1: Element = crate::child(
            {
                let parent_view_count = Rc::clone(&parent_view_count);
                let child_view_count = Rc::clone(&child_view_count);
                move || MemoParentWithChild {
                    parent_view_count: Rc::clone(&parent_view_count),
                    child_view_count: Rc::clone(&child_view_count),
                }
            },
            (),
        )
        .key("memo-parent");
        registry.expand_in_host(&mut host, None, root1, epoch1, Rect::default());
        registry.sweep(epoch1);

        let child_scope = find_component_by_key(&registry, &Key::from("memo-child"))
            .expect("expected mounted child")
            .1;
        assert!(
            registry
                .update_by_scope(child_scope, Box::new(Msg::Inc))
                .expect("child update should succeed")
                .is_dirty()
        );
        let replacement = registry
            .refresh_scope_in_place(child_scope, Rect::default())
            .expect("expected scope refresh to succeed");
        let memo_parent_scope = find_component_by_key(&registry, &Key::from("memo-parent"))
            .expect("expected mounted memo parent")
            .1;
        assert_eq!(replacement.scope, memo_parent_scope);
        assert_eq!(texts_in_order(&replacement.expanded), vec!["child:1"]);

        let epoch2 = registry.begin_epoch();
        let root2: Element = crate::child(
            {
                let parent_view_count = Rc::clone(&parent_view_count);
                let child_view_count = Rc::clone(&child_view_count);
                move || MemoParentWithChild {
                    parent_view_count: Rc::clone(&parent_view_count),
                    child_view_count: Rc::clone(&child_view_count),
                }
            },
            (),
        )
        .key("memo-parent");
        let expanded2 = registry.expand_in_host(&mut host, None, root2, epoch2, Rect::default());
        registry.sweep(epoch2);

        assert_eq!(parent_view_count.get(), 1);
        assert_eq!(child_view_count.get(), 2);
        assert_eq!(texts_in_order(&expanded2), vec!["child:1"]);
    }

    #[test]
    fn theme_change_rethemes_memoized_child_without_rerendering_view() {
        let mut registry = new_registry();
        let mut host = HostState::default();
        let view_count = Rc::new(Cell::new(0));
        let theme_one = Theme::default().primary(Style::new().fg(Color::Red));
        let theme_two = Theme::default().primary(Style::new().fg(Color::Blue));

        let epoch1 = registry.begin_epoch();
        let root1: Element = ThemeProvider::new(theme_one.clone())
            .child(
                crate::child(
                    {
                        let view_count = Rc::clone(&view_count);
                        move || MemoLabel {
                            view_count: Rc::clone(&view_count),
                        }
                    },
                    "memo",
                )
                .key("memo-theme-child"),
            )
            .into();
        let expanded1 = registry.expand_in_host(&mut host, None, root1, epoch1, Rect::default());
        registry.sweep(epoch1);

        let epoch2 = registry.begin_epoch();
        let root2: Element = ThemeProvider::new(theme_two.clone())
            .child(
                crate::child(
                    {
                        let view_count = Rc::clone(&view_count);
                        move || MemoLabel {
                            view_count: Rc::clone(&view_count),
                        }
                    },
                    "memo",
                )
                .key("memo-theme-child"),
            )
            .into();
        let expanded2 = registry.expand_in_host(&mut host, None, root2, epoch2, Rect::default());
        registry.sweep(epoch2);

        assert_eq!(view_count.get(), 1);
        // Theme defaults are no longer baked into the memoized element; the
        // active theme is reattached to realized nodes during reconciliation.
        assert_eq!(first_text_fg(&expanded1), None);
        assert_eq!(first_text_fg(&expanded2), None);
    }

    #[test]
    fn theme_dependency_invalidates_memoized_component() {
        let mut registry = new_registry();
        let mut host = HostState::default();
        let view_count = Rc::new(Cell::new(0));
        let theme_one = Theme::default().primary(Style::new().fg(Color::Red));
        let theme_two = Theme::default().primary(Style::new().fg(Color::Blue));

        let epoch1 = registry.begin_epoch();
        let root1: Element = ThemeProvider::new(theme_one)
            .child(
                crate::child(
                    {
                        let view_count = Rc::clone(&view_count);
                        move || ThemeAwareMemoLabel {
                            view_count: Rc::clone(&view_count),
                        }
                    },
                    "memo",
                )
                .key("theme-aware-child"),
            )
            .into();
        registry.expand_in_host(&mut host, None, root1, epoch1, Rect::default());
        registry.sweep(epoch1);

        let epoch2 = registry.begin_epoch();
        let root2: Element = ThemeProvider::new(theme_two)
            .child(
                crate::child(
                    {
                        let view_count = Rc::clone(&view_count);
                        move || ThemeAwareMemoLabel {
                            view_count: Rc::clone(&view_count),
                        }
                    },
                    "memo",
                )
                .key("theme-aware-child"),
            )
            .into();
        registry.expand_in_host(&mut host, None, root2, epoch2, Rect::default());
        registry.sweep(epoch2);

        assert_eq!(view_count.get(), 2);
    }

    /// Non-memoized wrapper that hosts a memoized child.
    #[derive(Clone)]
    struct NonMemoWrapper {
        wrapper_view_count: Rc<Cell<usize>>,
        child_view_count: Rc<Cell<usize>>,
    }

    impl Component for NonMemoWrapper {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        // No memo_key - this component is NOT memoized.

        fn view(&self, _ctx: &Context<Self>) -> Element {
            self.wrapper_view_count
                .set(self.wrapper_view_count.get() + 1);
            crate::child(
                {
                    let child_view_count = Rc::clone(&self.child_view_count);
                    move || MemoCounterChild {
                        view_count: Rc::clone(&child_view_count),
                    }
                },
                (),
            )
            .key("inner-child")
        }

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }
    }

    /// Memoized grandparent that hosts a non-memoized wrapper.
    #[derive(Clone)]
    struct MemoGrandparent {
        grandparent_view_count: Rc<Cell<usize>>,
        wrapper_view_count: Rc<Cell<usize>>,
        child_view_count: Rc<Cell<usize>>,
    }

    impl Component for MemoGrandparent {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn memo_key(&self, _props: &Self::Properties, _ctx: &Context<Self>) -> Option<u64> {
            Some(1)
        }

        fn view(&self, _ctx: &Context<Self>) -> Element {
            self.grandparent_view_count
                .set(self.grandparent_view_count.get() + 1);
            crate::child(
                {
                    let wrapper_view_count = Rc::clone(&self.wrapper_view_count);
                    let child_view_count = Rc::clone(&self.child_view_count);
                    move || NonMemoWrapper {
                        wrapper_view_count: Rc::clone(&wrapper_view_count),
                        child_view_count: Rc::clone(&child_view_count),
                    }
                },
                (),
            )
            .key("wrapper")
        }

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }
    }

    #[test]
    fn refresh_propagates_through_nonmemoized_intermediate_parent() {
        let mut registry = new_registry();
        let mut host = HostState::default();
        let grandparent_view_count = Rc::new(Cell::new(0));
        let wrapper_view_count = Rc::new(Cell::new(0));
        let child_view_count = Rc::new(Cell::new(0));

        // First render: grandparent (memoized) → wrapper (not memoized) → child (memoized).
        let epoch1 = registry.begin_epoch();
        let root1: Element = crate::child(
            {
                let gp = Rc::clone(&grandparent_view_count);
                let w = Rc::clone(&wrapper_view_count);
                let c = Rc::clone(&child_view_count);
                move || MemoGrandparent {
                    grandparent_view_count: Rc::clone(&gp),
                    wrapper_view_count: Rc::clone(&w),
                    child_view_count: Rc::clone(&c),
                }
            },
            (),
        )
        .key("grandparent");
        registry.expand_in_host(&mut host, None, root1, epoch1, Rect::default());
        registry.sweep(epoch1);

        assert_eq!(grandparent_view_count.get(), 1);
        assert_eq!(child_view_count.get(), 1);

        // Mutate the inner memoized child.
        let child_scope = find_component_by_key(&registry, &Key::from("inner-child"))
            .expect("expected mounted inner child")
            .1;
        assert!(
            registry
                .update_by_scope(child_scope, Box::new(Msg::Inc))
                .expect("child update should succeed")
                .is_dirty()
        );

        // In-place refresh of the child.
        let replacement = registry
            .refresh_scope_in_place(child_scope, Rect::default())
            .expect("expected scope refresh to succeed");
        let grandparent_scope = find_component_by_key(&registry, &Key::from("grandparent"))
            .expect("expected mounted grandparent")
            .1;
        assert_eq!(replacement.scope, grandparent_scope);
        assert_eq!(texts_in_order(&replacement.expanded), vec!["child:1"]);

        // Second render: grandparent should reuse its cache (which should now
        // contain the updated child text), without re-running grandparent's view.
        let epoch2 = registry.begin_epoch();
        let root2: Element = crate::child(
            {
                let gp = Rc::clone(&grandparent_view_count);
                let w = Rc::clone(&wrapper_view_count);
                let c = Rc::clone(&child_view_count);
                move || MemoGrandparent {
                    grandparent_view_count: Rc::clone(&gp),
                    wrapper_view_count: Rc::clone(&w),
                    child_view_count: Rc::clone(&c),
                }
            },
            (),
        )
        .key("grandparent");
        let expanded2 = registry.expand_in_host(&mut host, None, root2, epoch2, Rect::default());
        registry.sweep(epoch2);

        // Grandparent view should NOT have been called again.
        assert_eq!(grandparent_view_count.get(), 1);
        // Child was refreshed exactly once more (in-place).
        assert_eq!(child_view_count.get(), 2);
        // The final output must show the updated child text.
        assert_eq!(texts_in_order(&expanded2), vec!["child:1"]);
    }

    #[cfg(feature = "devtools")]
    #[test]
    fn devtools_memo_counters_track_hits_and_misses() {
        let mut registry = new_registry();
        let mut host = HostState::default();
        let view_count = Rc::new(Cell::new(0));

        let _ = super::take_memo_frame_stats();

        let epoch1 = registry.begin_epoch();
        let root1: Element = crate::child(
            {
                let view_count = Rc::clone(&view_count);
                move || MemoLabel {
                    view_count: Rc::clone(&view_count),
                }
            },
            "memo",
        )
        .key("memo-root");
        registry.expand_in_host(&mut host, None, root1, epoch1, Rect::default());
        registry.sweep(epoch1);

        let epoch2 = registry.begin_epoch();
        let root2: Element = crate::child(
            {
                let view_count = Rc::clone(&view_count);
                move || MemoLabel {
                    view_count: Rc::clone(&view_count),
                }
            },
            "memo",
        )
        .key("memo-root");
        registry.expand_in_host(&mut host, None, root2, epoch2, Rect::default());
        registry.sweep(epoch2);

        let stats = super::take_memo_frame_stats();
        assert_eq!(stats.hits, 1);
        assert_eq!(stats.misses, 1);
        let cleared = super::take_memo_frame_stats();
        assert_eq!((cleared.hits, cleared.misses), (0, 0));
    }

    #[cfg(feature = "devtools")]
    #[test]
    fn devtools_memo_counters_count_prop_change_as_miss() {
        let mut registry = new_registry();
        let mut host = HostState::default();
        let view_count = Rc::new(Cell::new(0));

        let _ = super::take_memo_frame_stats();

        let epoch1 = registry.begin_epoch();
        let root1: Element = crate::child(
            {
                let view_count = Rc::clone(&view_count);
                move || MemoLabel {
                    view_count: Rc::clone(&view_count),
                }
            },
            "memo-a",
        )
        .key("memo-root");
        registry.expand_in_host(&mut host, None, root1, epoch1, Rect::default());
        registry.sweep(epoch1);

        let epoch2 = registry.begin_epoch();
        let root2: Element = crate::child(
            {
                let view_count = Rc::clone(&view_count);
                move || MemoLabel {
                    view_count: Rc::clone(&view_count),
                }
            },
            "memo-b",
        )
        .key("memo-root");
        registry.expand_in_host(&mut host, None, root2, epoch2, Rect::default());
        registry.sweep(epoch2);

        let stats = super::take_memo_frame_stats();
        assert_eq!(stats.hits, 0);
        assert_eq!(stats.misses, 2);
    }

    #[test]
    fn duplicate_state_key_siblings_last_writer_wins() {
        let mut registry = new_registry();
        let mut host = HostState::default();

        let epoch1 = registry.begin_epoch();
        let root1: Element = VStack::new()
            .child(crate::child::<Counter, _>(|| Counter, 1).component_state_key("dup"))
            .child(crate::child::<Counter, _>(|| Counter, 2).component_state_key("dup"))
            .into();
        let expanded1 = registry.expand_in_host(&mut host, None, root1, epoch1, Rect::default());
        registry.sweep(epoch1);

        // Both render; the second sibling reuses (and overwrites props on) the
        // same state-keyed instance, so the tree captures both expanded results.
        assert_eq!(texts_in_order(&expanded1), vec!["1:0", "2:0"]);

        let state_key: Key = "dup".into();
        let id = registry
            .state_key_index
            .get(&state_key)
            .copied()
            .expect("state key should be registered");
        assert!(registry.is_valid(id));
    }

    struct BranchA;

    impl Component for BranchA {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn view(&self, _ctx: &Context<Self>) -> Element {
            crate::child::<Counter, _>(|| Counter, 1).component_state_key("shared")
        }

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }
    }

    struct BranchB;

    impl Component for BranchB {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn view(&self, _ctx: &Context<Self>) -> Element {
            crate::child::<Counter, _>(|| Counter, 2).component_state_key("shared")
        }

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }
    }

    #[test]
    fn duplicate_state_key_separate_branches_survive() {
        let mut registry = new_registry();
        let mut host = HostState::default();

        // Epoch 1: render BranchA, which contains Counter with state_key "shared"
        let epoch1 = registry.begin_epoch();
        let root1: Element = crate::child::<BranchA, _>(|| BranchA, ());
        let expanded1 = registry.expand_in_host(&mut host, None, root1, epoch1, Rect::default());
        registry.sweep(epoch1);
        assert_eq!(texts_in_order(&expanded1), vec!["1:0"]);

        let state_key: Key = "shared".into();
        let id1 = registry
            .state_key_index
            .get(&state_key)
            .copied()
            .expect("registered");
        let scope1 = registry.arena.get(id1).scope;

        // Increment the counter so we can observe state survival.
        assert!(
            registry
                .update_by_scope(scope1, Box::new(Msg::Inc))
                .expect("ok")
                .is_dirty()
        );

        // Epoch 2: render BranchB instead; Counter should reuse the same
        // instance because the state key is global.
        let epoch2 = registry.begin_epoch();
        let root2: Element = crate::child::<BranchB, _>(|| BranchB, ());
        let expanded2 = registry.expand_in_host(&mut host, None, root2, epoch2, Rect::default());
        registry.sweep(epoch2);

        // Props changed from 1 to 2, but state (1) survived the branch switch.
        assert_eq!(texts_in_order(&expanded2), vec!["2:1"]);

        let id2 = registry
            .state_key_index
            .get(&state_key)
            .copied()
            .expect("registered");
        assert_eq!(
            id1, id2,
            "same instance should be reused across unrelated branches"
        );
    }

    struct OtherCounter;

    impl Component for OtherCounter {
        type Message = ();
        type Properties = ();
        type State = u32;

        fn create_state(&self, _props: &Self::Properties) -> Self::State {
            0
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            Text::new(format!("other:{}", ctx.state)).into()
        }

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }
    }

    #[test]
    fn duplicate_state_key_different_types_panic_or_warn() {
        let mut registry = new_registry();
        let mut host = HostState::default();

        let epoch1 = registry.begin_epoch();
        let root1: Element = VStack::new()
            .child(crate::child::<Counter, _>(|| Counter, 1).component_state_key("mixed"))
            .into();
        let expanded1 = registry.expand_in_host(&mut host, None, root1, epoch1, Rect::default());
        registry.sweep(epoch1);
        assert_eq!(texts_in_order(&expanded1), vec!["1:0"]);

        let state_key: Key = "mixed".into();
        let id1 = registry
            .state_key_index
            .get(&state_key)
            .copied()
            .expect("registered");

        // Epoch 2: different component type with the same state key.
        // The type mismatch prevents reuse, so a fresh instance is created.
        let epoch2 = registry.begin_epoch();
        let root2: Element = VStack::new()
            .child(
                crate::child::<OtherCounter, _>(|| OtherCounter, ()).component_state_key("mixed"),
            )
            .into();
        let expanded2 = registry.expand_in_host(&mut host, None, root2, epoch2, Rect::default());
        registry.sweep(epoch2);
        assert_eq!(texts_in_order(&expanded2), vec!["other:0"]);

        let id2 = registry
            .state_key_index
            .get(&state_key)
            .copied()
            .expect("registered");
        assert_ne!(
            id1, id2,
            "type mismatch should create a new instance rather than reuse"
        );
    }
}
