use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
#[cfg(feature = "devtools")]
use std::sync::Arc;

use rustc_hash::FxHashMap;

use crate::Result;
use crate::app::context::SurfaceMode;
use crate::app::input::command_registry::CommandRegistry;
use crate::callback::{CommandRx, CommandTx, Dispatcher, ScopeId};
use crate::core::component::{
    Component, Context, FocusContext, HoverContext, KeyUpdate, ScrollContext, Update, UpdateLevel,
};
use crate::core::element::{Element, ElementKind, Key};
use crate::core::event::KeyEvent;
use crate::core::nested::ComponentEvent;
use crate::core::node::{NodeId, NodeTree};
use crate::core::runtime_env::{RuntimeEnv, TranscriptEntry};
use crate::layout::LayoutEngine;
use crate::overlay::{OverlayEntry, OverlayManager};
use crate::style::{Rect, Theme};
use crate::widgets::ZStack;

pub(crate) type MsgQueue = Rc<RefCell<VecDeque<(ScopeId, Box<dyn Any>)>>>;
pub(crate) type PendingTranscriptQueue = Rc<RefCell<VecDeque<TranscriptEntry>>>;
pub(crate) type TranscriptHistory = Rc<RefCell<Vec<TranscriptEntry>>>;
pub(crate) const EXTRA_ROOT_WRAPPER_KEY: &str = "__tui_lipan_extra_root_wrapper";

pub(crate) enum FocusRequest {
    Key(Key),
    Clear,
    Next,
    Prev,
}

enum ReconcileRoot<'a> {
    Borrowed(&'a Element),
    Owned(Box<Element>),
}

impl ReconcileRoot<'_> {
    fn as_element(&self) -> &Element {
        match self {
            Self::Borrowed(element) => element,
            Self::Owned(element) => element.as_ref(),
        }
    }
}

fn root_element_for_reconcile<'a>(
    base: &'a Element,
    extra_root_enabled: bool,
    extra: Option<&'a Element>,
) -> Option<ReconcileRoot<'a>> {
    if extra_root_enabled {
        let extra = extra?;
        Some(ReconcileRoot::Owned(Box::new(
            Element::from(
                ZStack::new()
                    .passthrough(true)
                    .child(base.clone())
                    .child(extra.clone()),
            )
            .key(EXTRA_ROOT_WRAPPER_KEY),
        )))
    } else {
        Some(ReconcileRoot::Borrowed(base))
    }
}

/// Resolve the theme active at the app content root, so the DevTools extra root
/// (and its wrapper `ThemeProvider`) match what `App::background(ScreenBackground::Theme)` reads
/// from `app_content_root_node().active_theme()`.
///
/// Reconcile treats `ThemeProvider`/`ContextProvider` as transparent wrappers
/// that create no node of their own: it pushes the provider theme and descends,
/// so the first real (node-creating) element bakes in the innermost provider
/// theme in scope. Mirror that here by walking down through those wrappers
/// instead of only inspecting the top-level element, otherwise an app whose root
/// nests its `ThemeProvider` under a context provider (or a second provider)
/// would leave DevTools stuck on the stale startup theme while the app content
/// tracked the live one.
fn root_active_theme_for_extra_root(default_theme: &Theme, root: &Element) -> Theme {
    let mut theme = default_theme;
    let mut el = root;
    loop {
        match &el.kind {
            ElementKind::ThemeProvider(provider) => {
                theme = &provider.theme;
                el = &provider.child;
            }
            ElementKind::ContextProvider(provider) => {
                el = &provider.child;
            }
            _ => return theme.clone(),
        }
    }
}

/// A single target along the bottom-up bubbling chain from a focused widget.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BubbleStep {
    Component(ScopeId),
    FocusGroup(NodeId),
}

#[derive(Debug, Default)]
pub(crate) struct BubbleKeyResult {
    pub(crate) handled: bool,
    /// The component that consumed the key.
    pub(crate) handled_by: Option<ScopeId>,
    // A handler can request a refresh even when the key continues to its parent.
    pub(crate) updates: smallvec::SmallVec<[(ScopeId, UpdateLevel); 2]>,
}

pub(crate) struct RuntimeCore<C: Component> {
    pub(crate) component: C,
    pub(crate) surface_mode: SurfaceMode,
    pub(crate) theme: Theme,
    app_theme_generation: u64,
    pub(crate) theme_explicit: bool,
    pub(crate) system_theme: bool,
    pub(crate) ctx: Context<C>,
    pub(crate) queue: MsgQueue,
    lifecycle_updates: VecDeque<(ScopeId, UpdateLevel)>,
    pub(crate) pending_transcript_entries: PendingTranscriptQueue,
    pub(crate) transcript_history: TranscriptHistory,
    pub(crate) command_tx: CommandTx,
    pub(crate) command_rx: CommandRx,
    pub(crate) command_wake: crate::callback::CommandWake,
    pub(crate) wake_on_dispatch: Rc<Cell<bool>>,
    accepting_messages: Rc<Cell<bool>>,
    initialized: bool,
    unmounted: bool,
    /// The root viewport mounted components last saw, so each change reaches
    /// `Component::on_viewport_changed` once.
    notified_viewport: Option<Rect>,
    pub(crate) focus: Rc<FocusContext>,
    pub(crate) hover: Rc<HoverContext>,
    pub(crate) scroll: Rc<ScrollContext>,
    pub(crate) overlay_manager: Rc<RefCell<crate::overlay::OverlayManager>>,
    pub(crate) components: crate::core::nested::ComponentRegistry,
    root_memo_deps: crate::core::runtime_env::MemoDependencySnapshot,
    pub(crate) root_host: crate::core::nested::HostState,
    pub(crate) extra_root_host: crate::core::nested::HostState,
    pub(crate) tree: NodeTree,
    /// A drag out of the app a widget offered, which the runtime runs.
    drag_out: crate::dnd::drag_out::DragOut,
    pub(crate) cached_expanded_element: Option<Element>,
    pub(crate) cached_extra_expanded_element: Option<Element>,
    pub(crate) extra_root_element: Option<Element>,
    /// Cached overlay entries with the generation they were cloned at.
    /// Avoids deep-cloning every frame when overlays haven't changed.
    cached_overlays: Option<(u64, Rc<[OverlayEntry]>)>,
    /// Resize status for all reconciliation passes of a terminal frame.
    layout_host_resized: Option<bool>,
    /// Visible overlay placement bounds when they differ from layout bounds
    /// (for example in `InlineHeight::Auto`, where the viewport can grow to fit
    /// open popovers or cap taller base content without stretching the layout).
    overlay_bounds: Option<Rect>,
    /// Maximum viewport bounds available to grow an `InlineHeight::Auto`
    /// viewport for open popovers.
    popover_expand_bounds: Option<Rect>,
    #[cfg(debug_assertions)]
    pub(crate) debug_last_root_view_before_expand: Option<Element>,
}

pub(crate) struct RuntimeCoreConfig {
    pub motion: crate::MotionPreference,
    pub viewport: Rect,
    pub theme: Theme,
    pub theme_explicit: bool,
    pub system_theme: bool,
    pub surface_mode: SurfaceMode,
    pub clock_mode: crate::automation::ClockMode,
    pub mouse_capture: Rc<Cell<bool>>,
    pub clipboard: Rc<crate::clipboard::ClipboardService>,
    pub clipboard_config: crate::clipboard::ClipboardConfig,
    pub host_terminal_color_refresh_enabled: bool,
}

impl<C> RuntimeCore<C>
where
    C: Component,
{
    /// The root context can temporarily use a provider theme or a pending theme
    /// request. Recheck the palette only when that context actually changed.
    fn restore_app_theme(&mut self) {
        if self.ctx.env().active_theme_generation.get() != self.app_theme_generation {
            self.ctx.set_active_theme(&self.theme);
            self.app_theme_generation = self.ctx.env().active_theme_generation.get();
        }
    }

    /// Make `theme` the app-wide theme. Returns whether it changed.
    pub(crate) fn set_app_theme(&mut self, theme: Theme, request_repaint: bool) -> bool {
        self.theme_explicit = true;
        if self.theme == theme {
            return false;
        }
        self.ctx.set_active_theme(&theme);
        self.app_theme_generation = self.ctx.env().active_theme_generation.get();
        self.tree.set_base_active_theme(theme.clone());
        self.theme = theme;
        if request_repaint {
            self.ctx.request_full_repaint();
        }
        true
    }

    /// Consume any pending `Context::set_theme` / `Context::follow_system_theme` request and
    /// update the app-wide theme. Returns whether the theme changed.
    pub(crate) fn sync_theme_request(&mut self, request_repaint: bool) -> bool {
        use crate::core::runtime_env::ThemeRequest;
        let Some(request) = self.ctx.env().take_theme_request() else {
            return false;
        };
        match request {
            ThemeRequest::Fixed(theme) => {
                self.system_theme = false;
                self.set_app_theme(*theme, request_repaint)
            }
            ThemeRequest::System => {
                self.system_theme = true;
                match self.ctx.env().host_terminal_colors() {
                    Some(colors) => {
                        self.set_app_theme(Theme::from_host_colors(colors), request_repaint)
                    }
                    None => {
                        self.ctx.env().request_host_terminal_color_refresh();
                        false
                    }
                }
            }
        }
    }

    /// Whether a view asked where focus is and focus moved since: resolving focus after
    /// reconciliation (a request from a handler, a removed node, an overlay) left it stale.
    pub(crate) fn views_read_stale_focus(&self) -> bool {
        let generation = self.focus.generation();
        // The root view runs on every full pass, so an unchanged generation since then means
        // focus did not move under any view of this pass.
        if self.root_memo_deps.focus_generation == generation {
            return false;
        }
        self.root_memo_deps.read_focus_before(generation)
            || self.components.any_view_read_focus_before(generation)
    }

    /// Full root component type name for diagnostics and tracing.
    #[cfg_attr(not(feature = "devtools"), allow(dead_code))]
    pub(crate) fn root_component_name(&self) -> &'static str {
        std::any::type_name::<C>()
    }

    /// Let an off-screen render resolve late-bound paints and amounts, as the on-screen draw does.
    ///
    /// Without it a capture shows every running fade or pulse at its resting value. The scope is
    /// partial: a capture is not a paint of the screen, so it must not change what the registry
    /// knows about which animations the screen shows and where.
    pub(crate) fn capture_animations(&self) -> crate::animation::registry::RenderRegistryScope {
        crate::animation::registry::set_render_registry(
            Rc::clone(&self.ctx.env().animations),
            self.ctx.env().clock.elapsed(),
            crate::animation::registry::PaintExtent::Partial,
        )
    }

    pub(crate) fn new(component: C, props: C::Properties, config: RuntimeCoreConfig) -> Self {
        let RuntimeCoreConfig {
            motion,
            viewport,
            theme,
            theme_explicit,
            system_theme,
            surface_mode,
            clock_mode,
            mouse_capture,
            clipboard,
            clipboard_config,
            host_terminal_color_refresh_enabled,
        } = config;
        let (command_tx, command_rx, command_wake) = CommandTx::channel();
        let queue: MsgQueue = Rc::new(RefCell::new(VecDeque::new()));
        let accepting_messages = Rc::new(Cell::new(true));
        let wake_on_dispatch = Rc::new(Cell::new(false));
        let runtime_id = crate::core::component::RuntimeId::next();
        let dispatcher = {
            let queue = queue.clone();
            let accepting_messages = accepting_messages.clone();
            let wake_on_dispatch = wake_on_dispatch.clone();
            let wake = command_wake.clone();
            Dispatcher::new(move |scope, msg| {
                if accepting_messages.get() {
                    #[cfg(all(unix, feature = "mcp"))]
                    let msg = crate::automation::mcp::tag_message(runtime_id, msg);
                    #[cfg(feature = "devtools")]
                    let msg = crate::devtools::trace::tag_message(msg);
                    queue.borrow_mut().push_back((scope, msg));
                    if wake_on_dispatch.get() {
                        wake.notify();
                    }
                }
            })
        };
        let quit = Rc::new(Cell::new(false));

        let focus = Rc::new(FocusContext::default());
        let hover = Rc::new(HoverContext::default());
        let scroll = Rc::new(ScrollContext::default());
        let animations = Rc::new(crate::animation::AnimationRegistry::new(motion));
        let focus_request = Rc::new(RefCell::new(None));
        let clock = crate::core::runtime_env::SessionClock::new(clock_mode);
        let overlay_manager = Rc::new(RefCell::new(OverlayManager::with_clock(clock.clone())));
        overlay_manager.borrow_mut().motion = motion;
        overlay_manager
            .borrow_mut()
            .set_inline_mode(surface_mode.is_inline());
        let pending_transcript_entries: PendingTranscriptQueue =
            Rc::new(RefCell::new(VecDeque::new()));
        let transcript_history: TranscriptHistory = Rc::new(RefCell::new(Vec::new()));
        let full_repaint = Rc::new(Cell::new(false));
        let devtools_request = Rc::new(RefCell::new(None));
        #[cfg(feature = "devtools")]
        let devtools_metrics = Rc::new(crate::core::runtime_env::DevToolsMetrics::default());
        let pending_ui_snapshot = Rc::default();
        let paint_observers = Rc::default();
        let copy_feedback_request = Rc::new(RefCell::new(Vec::new()));
        let clipboard_config = Rc::new(RefCell::new(clipboard_config));
        let clipboard_config_changed = Rc::new(Cell::new(false));
        let active_theme = Rc::new(RefCell::new(theme.clone()));
        let active_theme_generation = Rc::new(Cell::new(1));
        let effect_phase = Rc::new(Cell::new(0));
        let host_terminal_colors = Rc::new(Cell::new(None));
        let host_terminal_color_generation = Rc::new(Cell::new(0));
        let host_terminal_color_refresh_requested = Rc::new(Cell::new(false));
        let mouse_capture_generation = Rc::new(Cell::new(1));
        let modifier_key_reporting = Rc::new(Cell::new(false));
        let modifier_key_reporting_keeps_shift = Rc::new(Cell::new(true));
        let memo_dependency_recorder = Rc::new(RefCell::new(None));
        let command_chord_pending_since = Rc::new(Cell::new(None));
        let command_chord_reveal_delay = Rc::new(Cell::new(std::time::Duration::ZERO));
        let scroll_multiplier = Rc::new(Cell::new(crate::app::ScrollMultiplier::default()));
        let last_mouse = Rc::new(Cell::new(None));

        let env = RuntimeEnv {
            runtime_id,
            command_registry: CommandRegistry::default(),
            quit,
            focus: focus.clone(),
            hover: hover.clone(),
            scroll: scroll.clone(),
            animations: animations.clone(),
            overlay_manager: overlay_manager.clone(),
            focus_request,
            mouse_capture,
            pointer_mode: Rc::default(),
            modifier_key_reporting,
            modifier_key_reporting_keeps_shift,
            surface_mode,
            transcript_history: transcript_history.clone(),
            pending_transcript_entries: pending_transcript_entries.clone(),
            clipboard,
            clipboard_config,
            clipboard_config_changed,
            framework_keymap_request: Rc::default(),
            theme_request: Rc::default(),
            active_theme,
            active_theme_generation,
            has_provider_theme: Rc::new(Cell::new(false)),
            effect_phase,
            contexts: Default::default(),
            host_terminal_colors,
            host_color_scheme: Rc::new(Cell::new(None)),
            host_terminal_color_generation,
            host_terminal_color_refresh_requested,
            host_terminal_color_refresh_enabled,
            host_cursor_style: Rc::new(Cell::new(None)),
            mouse_capture_generation,
            memo_dependency_recorder,
            full_repaint,
            devtools_request,
            title_request: Rc::default(),
            announcement: Rc::default(),
            announcement_changed: Rc::default(),
            host_default_background: Rc::default(),
            host: Default::default(),
            host_cell: Default::default(),
            host_surface_limit: Default::default(),
            #[cfg(feature = "native-render")]
            native_disabled: Default::default(),
            host_drag_and_drop: Rc::default(),
            program_resume_host: Default::default(),
            #[cfg(feature = "devtools")]
            devtools_metrics,
            pending_ui_snapshot,
            paint_observers,
            #[cfg(feature = "terminal")]
            terminal_presentation_observers: Rc::default(),
            copy_feedback_request,
            command_chord_pending_since,
            command_chord_prefix: Rc::default(),
            command_chord_reveal_delay,
            command_chord_cancel: Rc::new(Cell::new(false)),
            tooltip_closed_at: Rc::default(),
            tooltip_fading: Rc::default(),
            tooltip_opened_at: Rc::default(),
            cursor_trail: Rc::new(Cell::new(None)),
            cursor_trail_skip: Rc::new(Cell::new(false)),
            scroll_multiplier,
            clock,
            activity: std::sync::Arc::new(crate::core::runtime_env::RuntimeActivity::new(
                command_wake.clone(),
            )),
            last_mouse,
        };

        let components = crate::core::nested::ComponentRegistry::new(
            crate::core::nested::ComponentRegistryConfig {
                dispatcher: dispatcher.clone(),
                command_tx: command_tx.clone(),
                env: env.clone(),
            },
        );

        env.host.set_wake(command_wake.clone());
        // A drag's file contents are read off the UI thread; reaching the outbox wakes the loop.
        {
            let wake = command_wake.clone();
            env.host_drag_and_drop
                .set_wake(std::sync::Arc::new(move || wake.notify()));
        }
        let scope = ScopeId(1);
        let ctx = Context::new(&component, scope, dispatcher, props, env, viewport);
        let mut tree = NodeTree::new();
        tree.motion = motion;
        tree.set_base_active_theme(theme.clone());

        Self {
            component,
            surface_mode,
            theme,
            theme_explicit,
            system_theme,
            app_theme_generation: ctx.env().active_theme_generation.get(),
            ctx,
            queue,
            lifecycle_updates: VecDeque::new(),
            pending_transcript_entries,
            transcript_history,
            command_tx,
            command_rx,
            command_wake,
            wake_on_dispatch,
            accepting_messages,
            initialized: false,
            unmounted: false,
            notified_viewport: None,
            focus,
            hover,
            scroll,
            overlay_manager,
            components,
            root_memo_deps: crate::core::runtime_env::MemoDependencySnapshot::default(),
            root_host: crate::core::nested::HostState::default(),
            extra_root_host: crate::core::nested::HostState::default(),
            tree,
            drag_out: Default::default(),
            cached_expanded_element: None,
            cached_extra_expanded_element: None,
            extra_root_element: None,
            cached_overlays: None,
            layout_host_resized: None,
            overlay_bounds: None,
            popover_expand_bounds: None,
            #[cfg(debug_assertions)]
            debug_last_root_view_before_expand: None,
        }
    }

    pub(crate) fn note_layout_host_size(&mut self, width: u16, height: u16) {
        let resized = self.tree.note_host_size((width, height));
        *self.layout_host_resized.get_or_insert(false) |= resized;
    }

    pub(crate) fn finish_layout_frame(&mut self) {
        self.layout_host_resized = None;
    }

    fn host_resized_for_layout(&mut self, bounds: Rect) -> bool {
        self.layout_host_resized
            .unwrap_or_else(|| self.tree.note_host_size((bounds.w, bounds.h)))
    }

    pub(crate) fn set_inline_overlay_bounds(
        &mut self,
        overlay_bounds: Option<Rect>,
        popover_expand_bounds: Option<Rect>,
    ) {
        self.overlay_bounds = overlay_bounds;
        self.popover_expand_bounds = popover_expand_bounds;
    }

    #[cfg(feature = "devtools")]
    pub(crate) fn set_extra_root_element(&mut self, element: Option<Element>) {
        if element.is_none() && self.extra_root_element.is_some() {
            // Clear the host state so stale ComponentIds from the previous
            // devtools session are not fed back into `reuse_plan` when the
            // panel is re-opened.  Without this, swept arena slots are
            // accessed through dangling IDs, causing an "invalid arena id"
            // panic.
            self.extra_root_host = Default::default();
        }
        self.extra_root_element = element;
    }

    /// The scope of the component the extra root mounts (the DevTools panel), once it is mounted.
    #[cfg(feature = "devtools")]
    pub(crate) fn extra_root_scope(&self) -> Option<ScopeId> {
        self.extra_root_element.as_ref()?;
        self.extra_root_host
            .slots_prev
            .values()
            .flatten()
            .find_map(|&id| self.components.scope_for_id(id))
    }

    #[cfg(test)]
    #[cfg(test)]
    pub(crate) fn new_test(
        component: C,
        props: C::Properties,
        viewport: Rect,
        theme: Theme,
        surface_mode: SurfaceMode,
        mouse_capture: Rc<Cell<bool>>,
    ) -> Self {
        Self::new_test_with_clock(
            component,
            props,
            viewport,
            theme,
            surface_mode,
            mouse_capture,
            crate::automation::ClockMode::Realtime,
        )
    }

    #[cfg(test)]
    pub(crate) fn new_test_with_clock(
        component: C,
        props: C::Properties,
        viewport: Rect,
        theme: Theme,
        surface_mode: SurfaceMode,
        mouse_capture: Rc<Cell<bool>>,
        clock_mode: crate::automation::ClockMode,
    ) -> Self {
        Self::new(
            component,
            props,
            RuntimeCoreConfig {
                motion: Default::default(),
                viewport,
                theme,
                theme_explicit: false,
                system_theme: false,
                surface_mode,
                clock_mode,
                mouse_capture,
                clipboard: crate::clipboard::test_clipboard(),
                clipboard_config: crate::clipboard::ClipboardConfig::default(),
                host_terminal_color_refresh_enabled: false,
            },
        )
    }

    #[cfg(test)]
    pub(crate) fn new_test_transcript(
        component: C,
        props: C::Properties,
        viewport: Rect,
        theme: Theme,
        mouse_capture: Rc<Cell<bool>>,
    ) -> Self {
        Self::new(
            component,
            props,
            RuntimeCoreConfig {
                motion: Default::default(),
                viewport,
                theme,
                theme_explicit: false,
                system_theme: false,
                surface_mode: SurfaceMode::InlineTranscript {
                    height: crate::app::context::InlineHeight::Fixed(8),
                    startup: crate::app::context::InlineStartupPolicy::PreserveHost,
                },
                clock_mode: crate::automation::ClockMode::Controlled,
                mouse_capture,
                clipboard: crate::clipboard::test_clipboard(),
                clipboard_config: crate::clipboard::ClipboardConfig::default(),
                host_terminal_color_refresh_enabled: false,
            },
        )
    }

    /// Return a cached clone of the overlay entries, only re-cloning when the
    /// overlay manager's generation has advanced. The `Rc` wrapper makes cache
    /// hits essentially free (just a ref-count bump).
    fn overlay_snapshot(&mut self) -> Rc<[OverlayEntry]> {
        let current_gen = self.overlay_manager.borrow().generation();
        if let Some((cached_gen, ref entries)) = self.cached_overlays
            && cached_gen == current_gen
        {
            return Rc::clone(entries);
        }
        let entries: Rc<[OverlayEntry]> = self.overlay_manager.borrow().entries().to_vec().into();
        self.cached_overlays = Some((current_gen, Rc::clone(&entries)));
        entries
    }

    #[cfg(all(feature = "dev-reload", not(target_arch = "wasm32")))]
    pub(crate) fn save_reload_state(&self) -> serde_json::Value {
        self.components.save_reload_state(
            self.root_component_name(),
            self.component.save_reload_state(&self.ctx),
        )
    }

    #[cfg(all(feature = "dev-reload", not(target_arch = "wasm32")))]
    pub(crate) fn restore_reload_state(&mut self, state: serde_json::Value) {
        self.components
            .start_reload_session(state, self.root_component_name());
    }

    pub(crate) fn init(&mut self) {
        if self.initialized || self.unmounted {
            return;
        }
        self.initialized = true;
        self.restore_app_theme();
        #[cfg(all(feature = "dev-reload", not(target_arch = "wasm32")))]
        if let Some(reload) = &mut self.components.reload {
            reload.restore_root(&mut self.component, &mut self.ctx);
        }
        self.component
            .init(&mut self.ctx)
            .run(&self.command_tx, self.ctx.env());
    }

    pub(crate) fn shutdown(&mut self) {
        if self.unmounted {
            return;
        }
        self.accepting_messages.set(false);
        crate::core::component::cancel_deferred_commands(self.ctx.env().runtime_id);
        self.queue.borrow_mut().clear();
        self.lifecycle_updates.clear();
        if self.initialized {
            self.component.unmount(&mut self.ctx);
        }
        self.unmounted = true;
    }

    pub(crate) fn is_initialized(&self) -> bool {
        self.initialized && !self.unmounted
    }

    pub(crate) fn is_shutdown(&self) -> bool {
        self.unmounted
    }

    pub(crate) fn broadcast_component_event(&mut self, event: ComponentEvent<'_>) {
        if !self.is_initialized() {
            return;
        }
        self.restore_app_theme();
        let level = event
            .deliver(&mut self.component, &mut self.ctx)
            .run(&self.command_tx, self.ctx.env());
        if level != UpdateLevel::None {
            self.lifecycle_updates.push_back((ScopeId(1), level));
        }

        let trees = [
            self.cached_expanded_element.as_ref(),
            self.cached_extra_expanded_element.as_ref(),
        ];
        self.components.broadcast(
            trees.into_iter().flatten(),
            event,
            &mut self.lifecycle_updates,
        );
    }

    /// Set the root viewport for the coming views, first telling mounted components when it
    /// changed. The first viewport is the one `init` already saw, so it is not an event.
    fn set_root_viewport(&mut self, viewport: Rect) {
        self.ctx.set_viewport(viewport);
        if self
            .notified_viewport
            .replace(viewport)
            .is_some_and(|previous| previous != viewport)
        {
            self.broadcast_component_event(ComponentEvent::Viewport(viewport));
        }
    }

    pub(crate) fn take_lifecycle_update(&mut self) -> Option<(ScopeId, UpdateLevel)> {
        if self.components.take_mount_requests_full() {
            self.lifecycle_updates
                .push_back((ScopeId(1), UpdateLevel::Full));
        }
        self.lifecycle_updates.pop_front()
    }

    /// Queue messages from other threads until `limit` are queued. Returns whether there may be
    /// more of them.
    pub(crate) fn queue_commands(&mut self, limit: usize) -> bool {
        let mut queue = self.queue.borrow_mut();
        while queue.len() < limit
            && let Ok((scope, msg)) = self.command_rx.try_recv()
        {
            queue.push_back((scope, msg));
        }
        let full = queue.len() >= limit;
        drop(queue);
        self.ctx.env().host.deliver();
        full
    }

    pub(crate) fn drain_commands(&mut self) {
        let mut queue = self.queue.borrow_mut();
        while let Ok((scope, msg)) = self.command_rx.try_recv() {
            let msg: Box<dyn Any> = msg;
            queue.push_back((scope, msg));
        }
        drop(queue);
        self.ctx.env().host.deliver();
    }

    pub(crate) fn wait_for_command(&mut self, timeout: std::time::Duration) -> bool {
        let woke = self.command_wake.wait(timeout);
        if woke {
            self.drain_commands();
        }
        woke
    }

    pub(crate) fn drain_due_timers(&self) -> usize {
        crate::core::component::advance_deferred_commands(
            self.ctx.env().now(),
            self.ctx.env().runtime_id,
        )
    }

    pub(crate) fn deferred_timer_counts(&self) -> (usize, usize) {
        crate::core::component::deferred_command_counts(
            self.ctx.env().now(),
            self.ctx.env().runtime_id,
        )
    }

    pub(crate) fn has_pending_transcript_entries(&self) -> bool {
        !self.pending_transcript_entries.borrow().is_empty()
    }

    pub(crate) fn take_pending_transcript_entries(&self) -> VecDeque<TranscriptEntry> {
        std::mem::take(&mut *self.pending_transcript_entries.borrow_mut())
    }

    pub(crate) fn clear_pending_transcript_entries(&self) {
        self.pending_transcript_entries.borrow_mut().clear();
    }

    pub(crate) fn has_transcript_history(&self) -> bool {
        !self.transcript_history.borrow().is_empty()
    }

    pub(crate) fn transcript_history_snapshot(&self) -> Vec<TranscriptEntry> {
        self.transcript_history.borrow().clone()
    }

    pub(crate) fn transcript_replay_document(
        &self,
        include_live_viewport: bool,
    ) -> Vec<TranscriptEntry> {
        let mut document = self.transcript_history.borrow().clone();
        if include_live_viewport && let Some(current) = self.cached_expanded_element.clone() {
            document.push(TranscriptEntry::Element(Box::new(current)));
        }
        document
    }

    pub(crate) fn take_full_repaint_request(&self) -> bool {
        self.ctx.take_full_repaint_request()
    }

    pub(crate) fn set_effect_phase(&self, phase: u64) {
        if self.tree.motion.full() {
            self.ctx.env().set_effect_phase(phase);
        }
    }

    pub(crate) fn update_from_boxed(
        &mut self,
        scope: ScopeId,
        msg: Box<dyn Any>,
    ) -> Result<UpdateLevel> {
        let update = self.dispatch_message(scope, msg)?;
        Ok(update.run(&self.command_tx, self.ctx.env()))
    }

    pub(crate) fn dispatch_message(&mut self, scope: ScopeId, msg: Box<dyn Any>) -> Result<Update> {
        #[cfg(all(unix, feature = "mcp"))]
        let (_origin, msg) = crate::automation::mcp::message_origin(self.ctx.env().runtime_id, msg);
        if scope == ScopeId(1) {
            self.restore_app_theme();
            let actual = std::any::type_name_of_val(msg.as_ref());
            let expected = std::any::type_name::<C::Message>();
            let component = std::any::type_name::<C>();
            let msg =
                msg.downcast::<C::Message>()
                    .map_err(|_| crate::Error::MessageTypeMismatch {
                        component,
                        expected,
                        actual,
                    })?;
            return Ok(self.component.update(*msg, &mut self.ctx));
        }

        self.components.update_by_scope(scope, msg)
    }

    /// Invoke the root-only host drag-and-drop callback.
    /// Returns the update, and whether the host began a drag the runtime offered: the pointer
    /// gesture under it is over, though its release will never arrive.
    pub(crate) fn on_host_drag_and_drop(
        &mut self,
        event: crate::dnd::TaggedEvent,
    ) -> (UpdateLevel, bool) {
        let channel = Rc::clone(&self.ctx.env().host_drag_and_drop);
        let tree = &self.tree;
        let outcome = self.drag_out.host_event(
            &event.event,
            |position| {
                let x = u16::try_from(position.cell_x).unwrap_or(u16::MAX);
                let y = u16::try_from(position.cell_y).unwrap_or(u16::MAX);
                tree.host_drag_at(x, y)
            },
            &channel,
        );
        if let crate::dnd::drag_out::DragOutcome::Consumed { started } = outcome {
            return (UpdateLevel::None, started);
        }
        (self.deliver_host_drag_and_drop(event), false)
    }

    pub(crate) fn on_direct_drop(&mut self, event: crate::dnd::DirectDrop) -> UpdateLevel {
        self.restore_app_theme();
        let update = self.component.on_direct_drop(event, &mut self.ctx);
        self.run_root_update(update)
    }

    /// Tell the app of files dropped on its host.
    pub(crate) fn on_files_dropped(&mut self, paths: &[std::path::PathBuf]) -> UpdateLevel {
        self.restore_app_theme();
        let update = self.component.on_files_dropped(paths, &mut self.ctx);
        self.run_root_update(update)
    }

    /// Ask the app what to do about its host being closed.
    pub(crate) fn on_close_requested(&mut self) -> UpdateLevel {
        self.restore_app_theme();
        let update = self.component.on_close_requested(&mut self.ctx);
        self.run_root_update(update)
    }

    pub(crate) fn on_unhandled_scroll(
        &mut self,
        event: crate::core::event::UnhandledScrollEvent,
    ) -> UpdateLevel {
        self.restore_app_theme();
        let update = self.component.on_unhandled_scroll(event, &mut self.ctx);
        self.run_root_update(update)
    }

    fn deliver_host_drag_and_drop(&mut self, event: crate::dnd::TaggedEvent) -> UpdateLevel {
        self.restore_app_theme();
        #[cfg(unix)]
        let terminal = crate::app::input::pixel_mouse::cell_size();
        #[cfg(not(unix))]
        let terminal = None;
        let host = self.ctx.env().host_cell.get();
        let cell = host
            .and_then(|cell| {
                Some((
                    u16::try_from(cell.width).ok()?,
                    u16::try_from(cell.height).ok()?,
                ))
            })
            .or(terminal);
        let event = crate::dnd::host::host_event(event, cell, |x, y| self.tree.keyed_at(x, y));
        let update = self.component.on_host_drag_and_drop(event, &mut self.ctx);
        self.run_root_update(update)
    }

    /// Offer drags to the host while a widget on screen offers one.
    pub(crate) fn sync_host_drag_offering(&self) {
        self.ctx
            .env()
            .host_drag_and_drop
            .sync_runtime_offering(|| self.tree.offers_host_drag());
    }

    fn run_root_update(&self, update: Update) -> UpdateLevel {
        update.run(&self.command_tx, self.ctx.env())
    }

    /// Collect components and focus groups from `focused` upward in tree order.
    pub(crate) fn collect_bubble_steps(
        &self,
        focused: NodeId,
    ) -> smallvec::SmallVec<[BubbleStep; 8]> {
        let mut steps = smallvec::SmallVec::new();
        let mut seen_scopes: smallvec::SmallVec<[ScopeId; 8]> = smallvec::SmallVec::new();
        let mut blocked_groups = false;

        if self.tree.is_valid(focused) {
            let mut cur = self.tree.node(focused).parent;
            while let Some(nid) = cur {
                if !self.tree.is_valid(nid) {
                    break;
                }
                let node = self.tree.node(nid);
                if let crate::core::node::NodeKind::Group(group) = &node.kind
                    && !seen_scopes.contains(&group.scope)
                {
                    seen_scopes.push(group.scope);
                    steps.push(BubbleStep::Component(group.scope));
                }
                if node.inert
                    || node.portal_suppressed
                    || node.focus_scope() == crate::widgets::FocusScope::Exclude
                {
                    blocked_groups = true;
                }
                if !blocked_groups && node.has_focus_group {
                    steps.push(BubbleStep::FocusGroup(nid));
                }
                if node.focus_scope() == crate::widgets::FocusScope::Contain {
                    blocked_groups = true;
                }
                cur = node.parent;
            }
        }

        if let Some(mut cur_scope) = seen_scopes.last().copied() {
            while cur_scope != ScopeId(1) {
                let next = self
                    .components
                    .parent_scope(cur_scope)
                    .unwrap_or(ScopeId(1));
                if next == cur_scope {
                    break;
                }
                if !seen_scopes.contains(&next) {
                    seen_scopes.push(next);
                    steps.push(BubbleStep::Component(next));
                }
                cur_scope = next;
            }
        }
        if !seen_scopes.contains(&ScopeId(1)) {
            steps.push(BubbleStep::Component(ScopeId(1)));
        }
        steps
    }

    pub(crate) fn dispatch_scope_key(
        &mut self,
        scope: ScopeId,
        key: KeyEvent,
        result: &mut BubbleKeyResult,
    ) -> bool {
        let KeyUpdate { handled, update } = if scope == ScopeId(1) {
            self.restore_app_theme();
            self.component.on_key(key, &mut self.ctx)
        } else {
            self.components.on_key_by_scope(scope, key)
        };
        if self.sync_theme_request(true) {
            result.updates.push((ScopeId(1), UpdateLevel::Full));
        }
        let level = update.run(&self.command_tx, self.ctx.env());
        if level != UpdateLevel::None {
            result.updates.push((scope, level));
        }
        result.handled = handled;
        result.handled_by = handled.then_some(scope);
        handled
    }

    pub(crate) fn dispatch_scope_paste(
        &mut self,
        scope: ScopeId,
        text: &str,
        origin: crate::PasteOrigin,
        result: &mut BubbleKeyResult,
    ) -> bool {
        let KeyUpdate { handled, update } = if scope == ScopeId(1) {
            self.restore_app_theme();
            self.component.on_paste(text, origin, &mut self.ctx)
        } else {
            self.components.on_paste_by_scope(scope, text, origin)
        };
        if self.sync_theme_request(true) {
            result.updates.push((ScopeId(1), UpdateLevel::Full));
        }
        let level = update.run(&self.command_tx, self.ctx.env());
        if level != UpdateLevel::None {
            result.updates.push((scope, level));
        }
        result.handled = handled;
        result.handled_by = handled.then_some(scope);
        handled
    }

    /// Bubble a key event up through component scopes, starting from the scope
    /// that contains `focused`.
    ///
    /// This is the core logic shared by `AppRunner::bubble_key` and `TestBackend::send_key`.
    pub(crate) fn bubble_key(
        &mut self,
        focused: Option<NodeId>,
        focused_key: Option<&Key>,
        key: KeyEvent,
    ) -> BubbleKeyResult {
        // Focus can move between frames (Tab, a click, a scripted focus) before the next
        // render; key handlers must see where it is now, not where the last frame left it.
        self.bubble_input(focused, focused_key, |runtime, scope| {
            if scope == ScopeId(1) {
                runtime.restore_app_theme();
                runtime.component.on_key(key, &mut runtime.ctx)
            } else {
                runtime.components.on_key_by_scope(scope, key)
            }
        })
    }

    pub(crate) fn bubble_paste(
        &mut self,
        focused: Option<NodeId>,
        focused_key: Option<&Key>,
        text: &str,
        origin: crate::PasteOrigin,
    ) -> BubbleKeyResult {
        // Pasting requires an actual focus target, never an unrelated mounted sibling.
        if !focused.is_some_and(|id| self.tree.is_valid(id) && !self.tree.node(id).inert) {
            return BubbleKeyResult::default();
        }
        self.bubble_input(focused, focused_key, |runtime, scope| {
            if scope == ScopeId(1) {
                runtime.restore_app_theme();
                runtime.component.on_paste(text, origin, &mut runtime.ctx)
            } else {
                runtime.components.on_paste_by_scope(scope, text, origin)
            }
        })
    }

    fn bubble_input(
        &mut self,
        focused: Option<NodeId>,
        focused_key: Option<&Key>,
        mut dispatch: impl FnMut(&mut Self, ScopeId) -> KeyUpdate,
    ) -> BubbleKeyResult {
        self.focus
            .update_from_tree(&self.tree, focused, focused_key);
        // A resolved target already identifies its owning scope, including the root.
        // Only genuinely unresolved focus falls back to the deepest mounted group.
        let scope = self
            .focus
            .focused_scope()
            .or_else(|| self.deepest_mounted_group_scope())
            .unwrap_or(ScopeId(1));

        let overlays = self.overlay_manager.borrow().generation();
        let mut result = BubbleKeyResult::default();
        let mut cur = scope;

        loop {
            let KeyUpdate { handled, update } = dispatch(self, cur);
            if self.sync_theme_request(true) {
                result.updates.push((ScopeId(1), UpdateLevel::Full));
            }
            let level = update.run(&self.command_tx, self.ctx.env());
            if level != UpdateLevel::None {
                result.updates.push((cur, level));
            }
            result.handled = handled;
            result.handled_by = handled.then_some(cur);

            if handled || cur == ScopeId(1) {
                break;
            }

            let next = self.components.parent_scope(cur).unwrap_or(ScopeId(1));
            if next == cur {
                break;
            }
            cur = next;
        }

        // A handler can open or dismiss a toast without changing its own view.
        if self.overlay_manager.borrow().generation() != overlays {
            result.updates.push((ScopeId(1), UpdateLevel::Full));
        }
        result
    }

    fn deepest_mounted_group_scope(&self) -> Option<ScopeId> {
        if !self.components.has_nested_components() {
            return None;
        }
        let mut best: Option<(usize, ScopeId)> = None;

        for node in self.tree.iter() {
            let crate::core::node::NodeKind::Group(group) = &node.kind else {
                continue;
            };
            if self.components.parent_scope(group.scope).is_none() {
                continue;
            }

            let mut depth = 0usize;
            let mut cur = Some(node.id);
            while let Some(id) = cur {
                if !self.tree.is_valid(id) {
                    break;
                }
                cur = self.tree.node(id).parent;
                depth += 1;
            }

            if best.is_none_or(|(best_depth, _)| depth >= best_depth) {
                best = Some((depth, group.scope));
            }
        }

        best.map(|(_, scope)| scope)
    }

    fn expand_extra_root(
        &mut self,
        theme: Option<Theme>,
        epoch: u32,
        bounds: Rect,
    ) -> Option<Element> {
        let theme = theme?;
        let extra = self.extra_root_element.clone()?;
        self.ctx.set_active_theme(&theme);
        let expanded =
            self.components
                .expand_in_host(&mut self.extra_root_host, None, extra, epoch, bounds);
        let child = crate::style::apply_document_theme_carve_out(&theme, expanded);
        Some(
            crate::widgets::ThemeProvider::new(theme)
                .child(child)
                .into(),
        )
    }

    pub(crate) fn render_element(
        &mut self,
        bounds: Rect,
        focused: Option<NodeId>,
        focused_key: Option<&Key>,
        hovered: Option<NodeId>,
    ) {
        #[cfg(feature = "image")]
        let _cells = crate::widgets::internal::layout_on_cells(self.ctx.env().host_cell.get());
        self.set_root_viewport(bounds);
        self.focus
            .update_from_tree(&self.tree, focused, focused_key);
        self.hover.update_from_tree(&self.tree, hovered);

        #[cfg(feature = "profiling-tracing")]
        let view_start = web_time::Instant::now();
        #[cfg(feature = "profiling-tracing")]
        let mut expand_ms = 0.0;
        const MAX_THEME_INIT_CHANGES: usize = 8;
        let mut theme_changes = 0;
        let (element, app_root_theme, epoch) = loop {
            self.restore_app_theme();
            #[cfg(feature = "devtools")]
            let view_start_devtools =
                crate::core::nested::frame_diagnostics_enabled().then(web_time::Instant::now);
            self.ctx.env().animations.note_view(ScopeId(1));
            self.ctx.begin_memo_dependency_capture();
            let root_element = {
                crate::probe_bucket!(crate::alloc_probe::VIEW);
                #[cfg(feature = "devtools")]
                let _owner =
                    crate::devtools::source::ViewOwner::enter(Some(self.root_component_name()));
                self.component.view(&self.ctx)
            };
            self.root_memo_deps = self.ctx.finish_memo_dependency_capture();
            #[cfg(feature = "devtools")]
            if let Some(start) = view_start_devtools {
                use crate::core::nested::{record_view_timing, short_type_name};
                record_view_timing(
                    ScopeId(1),
                    Arc::from(short_type_name(self.root_component_name())),
                    start.elapsed(),
                    None,
                );
            }

            #[cfg(debug_assertions)]
            {
                self.debug_last_root_view_before_expand = Some(root_element.clone());
            }

            #[cfg(feature = "profiling-tracing")]
            let expand_start = web_time::Instant::now();
            let epoch = self.components.begin_epoch();
            let app_root_theme = self
                .extra_root_element
                .as_ref()
                .map(|_| root_active_theme_for_extra_root(&self.theme, &root_element));
            let expanded = self.components.expand_in_host(
                &mut self.root_host,
                None,
                root_element,
                epoch,
                bounds,
            );
            #[cfg(feature = "profiling-tracing")]
            {
                expand_ms += expand_start.elapsed().as_secs_f64() * 1000.0;
            }
            // A newly mounted nested component's `init()` can call `Context::set_theme` or
            // `Context::follow_system_theme` during expansion; always consume the request and
            // rebuild so frame 0 (and every mount frame) renders the whole tree in the final
            // theme. Bound the count against oscillating cycles, scheduling a follow-up full
            // repaint if the cap is exceeded.
            if !self.sync_theme_request(false) {
                break (expanded, app_root_theme, epoch);
            }
            theme_changes += 1;
            if theme_changes > MAX_THEME_INIT_CHANGES {
                self.ctx.request_full_repaint();
                break (expanded, app_root_theme, epoch);
            }
        };
        #[cfg(feature = "profiling-tracing")]
        let view_ms = view_start.elapsed().as_secs_f64() * 1000.0;
        let element = {
            crate::probe_bucket!(crate::alloc_probe::THEME_CARVE_OUT);
            crate::style::apply_document_theme_carve_out(&self.theme, element)
        };
        // A component first opened later (or in the DevTools host) starts fresh.
        #[cfg(all(feature = "dev-reload", not(target_arch = "wasm32")))]
        if let Some(reload) = &mut self.components.reload {
            reload.finish_first_view();
        }
        let extra = self.expand_extra_root(app_root_theme, epoch, bounds);
        self.restore_app_theme();
        {
            crate::probe_bucket!(crate::alloc_probe::SWEEP);
            self.components.sweep(epoch);
        }

        let overlays = {
            crate::probe_bucket!(crate::alloc_probe::OVERLAY_SNAPSHOT);
            self.overlay_snapshot()
        };
        // Move element into cache instead of cloning - the previous deep clone
        // was the single largest allocation spike per frame.
        self.cached_expanded_element = Some(element);
        self.cached_extra_expanded_element = extra;

        #[cfg(feature = "profiling-tracing")]
        let reconcile_start = web_time::Instant::now();
        let host_resized = self.host_resized_for_layout(bounds);
        let base = self
            .cached_expanded_element
            .as_ref()
            .expect("expanded element should exist before reconciliation");
        let root = root_element_for_reconcile(
            base,
            self.extra_root_element.is_some(),
            self.cached_extra_expanded_element.as_ref(),
        )
        .expect("expanded extra root element should exist before reconciliation");
        self.tree.set_session_now(self.ctx.env().now());
        self.tree
            .wrap_root(self.extra_root_element.is_some(), EXTRA_ROOT_WRAPPER_KEY);
        {
            crate::probe_bucket!(crate::alloc_probe::RECONCILE);
            LayoutEngine::reconcile_with_overlay_bounds(
                &mut self.tree,
                root.as_element(),
                bounds,
                self.overlay_bounds.unwrap_or(bounds),
                self.popover_expand_bounds,
                host_resized,
                Some(self.focus.as_ref()),
                &overlays,
                !self.surface_mode.is_inline(),
            );
        }
        if !self.fill_lazy_scroll_views(bounds, focused, focused_key, hovered) {
            self.ctx.request_full_repaint();
        }
        self.scroll.update_from_tree(&self.tree);
        self.collect_animations();
        #[cfg(feature = "profiling-tracing")]
        tracing::trace!(
            target: "tui_lipan::perf",
            view_ms,
            expand_ms,
            reconcile_ms = reconcile_start.elapsed().as_secs_f64() * 1000.0,
        );
        // Hoverables/move-handlers/animation flags are tracked incrementally via
        // note_kind_set() during reconciliation - no DFS needed.
    }

    /// The scopes whose views must run again if hover moves to `hovered`.
    ///
    /// Empty means the element tree on screen is still correct and the frame can be a repaint.
    /// Knowing only that *some* view reads hover would be far too blunt to price a pointer
    /// movement — one keyed `has_hover_within_key` call would make every crossing anywhere in the
    /// window a full rebuild — and knowing *which* views care lets the frame be a layout pass over
    /// just those.
    pub(crate) fn hover_change_scopes(&self, hovered: Option<NodeId>) -> Vec<ScopeId> {
        self.ctx
            .env()
            .hover
            .scopes_needing_view(&self.tree, hovered)
    }

    pub(crate) fn reconcile_cached_element(
        &mut self,
        bounds: Rect,
        focused: Option<NodeId>,
        focused_key: Option<&Key>,
        hovered: Option<NodeId>,
    ) -> bool {
        if !self.reconcile_cached_once(bounds, focused, focused_key, hovered)
            || !self.fill_lazy_scroll_views(bounds, focused, focused_key, hovered)
        {
            return false;
        }
        self.scroll.update_from_tree(&self.tree);
        true
    }

    /// Input can seek past every mounted row. Expand just the affected scopes
    /// and settle their layout before drawing or resolving focus. This also
    /// covers TestBackend, which deliberately defers messages emitted by views.
    fn fill_lazy_scroll_views(
        &mut self,
        bounds: Rect,
        focused: Option<NodeId>,
        focused_key: Option<&Key>,
        hovered: Option<NodeId>,
    ) -> bool {
        for _ in 0..4 {
            if self.tree.lazy_scroll_scopes.is_empty() {
                return true;
            }
            let scopes = std::mem::take(&mut self.tree.lazy_scroll_scopes);
            let epoch = self.components.prepare_row_refresh(&scopes);
            if !self.refresh_cached_scopes(&scopes, bounds, hovered) {
                return false;
            }
            self.components.sweep(epoch);
            if !self.reconcile_cached_once(bounds, focused, focused_key, hovered) {
                return false;
            }
        }
        self.tree.lazy_scroll_scopes.is_empty()
    }

    fn reconcile_cached_once(
        &mut self,
        bounds: Rect,
        focused: Option<NodeId>,
        focused_key: Option<&Key>,
        hovered: Option<NodeId>,
    ) -> bool {
        if self.cached_expanded_element.is_none() {
            return false;
        }

        #[cfg(feature = "image")]
        let _cells = crate::widgets::internal::layout_on_cells(self.ctx.env().host_cell.get());
        self.set_root_viewport(bounds);
        self.focus
            .update_from_tree(&self.tree, focused, focused_key);
        // Chain only: any view that had to run for this frame already ran in
        // `refresh_cached_scopes`, and the questions on file are what keep the next crossing
        // priced correctly.
        self.hover.update_chain(&self.tree, hovered);

        let overlays = {
            crate::probe_bucket!(crate::alloc_probe::OVERLAY_SNAPSHOT);
            self.overlay_snapshot()
        };
        let host_resized = self.host_resized_for_layout(bounds);
        let base = self
            .cached_expanded_element
            .as_ref()
            .expect("expanded element should exist before reconciliation");
        let root = root_element_for_reconcile(
            base,
            self.extra_root_element.is_some(),
            self.cached_extra_expanded_element.as_ref(),
        )
        .expect("expanded extra root element should exist before reconciliation");
        self.tree.set_session_now(self.ctx.env().now());
        self.tree
            .wrap_root(self.extra_root_element.is_some(), EXTRA_ROOT_WRAPPER_KEY);
        {
            crate::probe_bucket!(crate::alloc_probe::RECONCILE);
            LayoutEngine::reconcile_with_overlay_bounds(
                &mut self.tree,
                root.as_element(),
                bounds,
                self.overlay_bounds.unwrap_or(bounds),
                self.popover_expand_bounds,
                host_resized,
                Some(self.focus.as_ref()),
                &overlays,
                !self.surface_mode.is_inline(),
            );
        }
        true
    }

    /// Refresh the cached element tree for the given scopes.
    ///
    /// Callers prepare the list before refreshing. A queued ancestor covers its descendants.
    pub(crate) fn refresh_cached_scopes(
        &mut self,
        scopes: &[ScopeId],
        viewport: Rect,
        hovered: Option<NodeId>,
    ) -> bool {
        if self.cached_expanded_element.is_none() && self.cached_overlays.is_none() {
            return false;
        }

        if scopes.is_empty() {
            return true;
        }

        #[cfg(feature = "image")]
        let _cells = crate::widgets::internal::layout_on_cells(self.ctx.env().host_cell.get());
        self.set_root_viewport(viewport);
        self.hover.begin_scoped_view(&self.tree, hovered, scopes);

        if scopes.contains(&ScopeId(1)) {
            self.ctx.set_viewport(viewport);
            self.restore_app_theme();

            self.ctx.env().animations.note_view(ScopeId(1));
            #[cfg(feature = "devtools")]
            let view_start_devtools =
                crate::core::nested::frame_diagnostics_enabled().then(web_time::Instant::now);
            self.ctx.begin_memo_dependency_capture();
            let element = {
                crate::probe_bucket!(crate::alloc_probe::VIEW);
                #[cfg(feature = "devtools")]
                let _owner =
                    crate::devtools::source::ViewOwner::enter(Some(self.root_component_name()));
                self.component.view(&self.ctx)
            };
            self.root_memo_deps = self.ctx.finish_memo_dependency_capture();
            #[cfg(feature = "devtools")]
            if let Some(start) = view_start_devtools {
                use crate::core::nested::{record_view_timing, short_type_name};
                record_view_timing(
                    ScopeId(1),
                    Arc::from(short_type_name(self.root_component_name())),
                    start.elapsed(),
                    None,
                );
            }

            let app_root_theme = self
                .extra_root_element
                .as_ref()
                .map(|_| root_active_theme_for_extra_root(&self.theme, &element));

            #[cfg(debug_assertions)]
            {
                self.debug_last_root_view_before_expand = Some(element.clone());
            }

            let epoch = self.components.begin_epoch();
            let element =
                self.components
                    .expand_in_host(&mut self.root_host, None, element, epoch, viewport);
            if self.sync_theme_request(false) {
                return false;
            }
            let element = {
                crate::probe_bucket!(crate::alloc_probe::THEME_CARVE_OUT);
                crate::style::apply_document_theme_carve_out(&self.theme, element)
            };
            let extra = self.expand_extra_root(app_root_theme, epoch, viewport);
            self.restore_app_theme();
            {
                crate::probe_bucket!(crate::alloc_probe::SWEEP);
                self.components.sweep(epoch);
            }
            self.cached_expanded_element = Some(element);
            self.cached_extra_expanded_element = extra;

            if scopes.len() == 1 {
                self.collect_animations();
                return true;
            }
        }

        let mut replacements =
            FxHashMap::with_capacity_and_hasher(scopes.len(), Default::default());
        for &scope in scopes {
            if scope == ScopeId(1) {
                continue;
            }
            let Some(refreshed) = self.components.refresh_scope_in_place(scope, viewport) else {
                return false;
            };
            if self.sync_theme_request(false) {
                return false;
            }
            let expanded = {
                crate::probe_bucket!(crate::alloc_probe::THEME_CARVE_OUT);
                crate::style::apply_document_theme_carve_out(&refreshed.theme, refreshed.expanded)
            };
            // Siblings under one memoized ancestor share its splice scope. Each later refresh
            // starts from the ancestor cache the earlier one updated, so the last entry wins.
            replacements.insert(refreshed.scope, expanded);
        }

        if !self.replace_scopes_in_cached_trees(replacements) {
            return false;
        }

        // Once, after every requested scope has run: a nested-only refresh closes the cycle too,
        // and a root refresh does not collect before the nested scopes after it have run. A
        // refresh that bails out above falls back to a full render, which collects on its own.
        self.collect_animations();
        true
    }

    /// Collect the animations no mounted view still owns: see `AnimationRegistry::end_frame_gc`.
    fn collect_animations(&self) {
        let components = &self.components;
        self.ctx
            .env()
            .animations
            .end_frame_gc(|scope| components.is_mounted_scope(scope));
    }

    /// Splice every refreshed scope into the cached trees with one walk per tree. Returns
    /// `false` when a scope is missing, so the caller falls back to a full render.
    fn replace_scopes_in_cached_trees(
        &mut self,
        mut replacements: FxHashMap<ScopeId, Element>,
    ) -> bool {
        if let Some(root) = self.cached_expanded_element.as_mut() {
            root.replace_group_children_by_scope(&mut replacements);
        }
        if let Some(extra_root) = self.cached_extra_expanded_element.as_mut() {
            extra_root.replace_group_children_by_scope(&mut replacements);
        }
        if !replacements.is_empty()
            && let Some((_gen, overlays)) = self.cached_overlays.as_mut()
        {
            for entry in Rc::make_mut(overlays).iter_mut() {
                if replacements.is_empty() {
                    break;
                }
                entry
                    .content
                    .replace_group_children_by_scope(&mut replacements);
            }
        }
        replacements.is_empty()
    }
}

impl<C: Component> Drop for RuntimeCore<C> {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
pub(crate) fn assert_inline_transcript_append_rejects_component_nodes() {
    use std::cell::Cell;
    use std::rc::Rc;

    use crate::core::component::{Component, Context, Update};
    use crate::core::element::Element;
    use crate::style::Theme;
    use crate::widgets::Text;

    #[derive(Clone)]
    enum Msg {
        WithComponent,
    }

    struct Probe;

    impl Component for Probe {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn view(&self, _ctx: &Context<Self>) -> Element {
            Text::new("probe").into()
        }
    }

    struct CommitComponent;

    impl Component for CommitComponent {
        type Message = Msg;
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
            match msg {
                Msg::WithComponent => {
                    ctx.append_transcript_element(
                        crate::widgets::Frame::new().child(crate::child(|| Probe, ())),
                    );
                }
            }
            Update::full()
        }

        fn view(&self, _ctx: &Context<Self>) -> Element {
            Text::new("root").into()
        }
    }

    let mouse_capture = Rc::new(Cell::new(true));
    let mut runtime = RuntimeCore::new_test_transcript(
        CommitComponent,
        (),
        Rect::default(),
        Theme::default(),
        mouse_capture,
    );

    assert!(!matches!(
        runtime
            .update_from_boxed(crate::callback::ScopeId(1), Box::new(Msg::WithComponent))
            .expect("update should succeed"),
        UpdateLevel::None
    ));
    assert!(runtime.take_pending_transcript_entries().is_empty());
}

#[cfg(test)]
pub(crate) fn assert_inline_surface_commit_render_path_is_unified() {
    use std::cell::Cell;
    use std::rc::Rc;

    use crate::core::component::{Component, Context, Update};
    use crate::core::element::Element;
    use crate::core::runtime_env::TranscriptEntry;
    use crate::style::{Rect, Theme};
    use crate::widgets::Text;

    #[derive(Clone)]
    enum Msg {
        AppendLinesAndElement,
    }

    struct Probe;

    impl Component for Probe {
        type Message = Msg;
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
            match msg {
                Msg::AppendLinesAndElement => {
                    ctx.append_transcript_lines(["line-a", "line-b"]);
                    ctx.append_transcript_element(Text::new("element-c"));
                }
            }
            Update::full()
        }

        fn view(&self, _ctx: &Context<Self>) -> Element {
            Text::new("root").into()
        }
    }

    let mouse_capture = Rc::new(Cell::new(true));
    let mut runtime = RuntimeCore::new_test_transcript(
        Probe,
        (),
        Rect::default(),
        Theme::default(),
        mouse_capture,
    );

    assert!(!matches!(
        runtime
            .update_from_boxed(
                crate::callback::ScopeId(1),
                Box::new(Msg::AppendLinesAndElement),
            )
            .expect("update should succeed"),
        UpdateLevel::None
    ));

    let pending = runtime.take_pending_transcript_entries();
    assert_eq!(pending.len(), 2);
    assert!(matches!(pending.front(), Some(TranscriptEntry::Lines(lines)) if lines.len() == 2));
    assert!(matches!(
        pending.back(),
        Some(TranscriptEntry::Element(element)) if matches!(element.kind, crate::core::element::ElementKind::Text(_))));
}

#[cfg(test)]
mod tests {
    #[cfg(all(feature = "dev-reload", not(target_arch = "wasm32")))]
    mod reload;
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use super::{ReconcileRoot, RuntimeCore, root_element_for_reconcile};
    use crate::app::context::SurfaceMode;
    use crate::callback::{Link, ScopeId};
    use crate::core::component::{Component, Context, KeyUpdate, Update, UpdateLevel};
    use crate::core::element::{Element, ElementKind, IntoElement, Key};
    use crate::core::event::{KeyCode, KeyEvent, KeyMods};
    use crate::core::node::NodeKind;
    use crate::core::runtime_env::TranscriptEntry;
    use crate::style::{Color, Rect, RichText, Span, Style, Theme};
    use crate::widgets::{Frame, Input, Modal, Text, ThemeProvider};

    #[test]
    fn root_element_for_reconcile_borrows_without_extra_root() {
        let base: Element = Text::new("base").into();

        let root = root_element_for_reconcile(&base, false, None).unwrap();

        match root {
            ReconcileRoot::Borrowed(element) => assert!(std::ptr::eq(element, &base)),
            ReconcileRoot::Owned(_) => panic!("root should be borrowed without an extra root"),
        }
    }

    #[test]
    fn root_element_for_reconcile_wraps_extra_root() {
        let base: Element = Text::new("base").into();
        let extra: Element = Text::new("extra").into();

        let root = root_element_for_reconcile(&base, true, Some(&extra)).unwrap();

        match &root.as_element().kind {
            ElementKind::ZStack(stack) => {
                assert!(stack.passthrough);
                assert_eq!(stack.children.len(), 2);
            }
            _ => panic!("extra root should be wrapped in a ZStack"),
        }
    }

    #[test]
    fn root_active_theme_for_extra_root_descends_through_provider_wrappers() {
        let default_theme = Theme::default().accent(Style::new().fg(Color::Rgb(1, 1, 1)));
        let root_theme = Theme::default().accent(Style::new().fg(Color::Rgb(2, 2, 2)));
        let inner_theme = Theme::default().accent(Style::new().fg(Color::Rgb(3, 3, 3)));
        let accent = |theme: &Theme| theme.accent.fg;

        // Top-level provider: its theme wins.
        let top: Element = ThemeProvider::new(root_theme.clone())
            .child(Text::new("root"))
            .into();
        assert_eq!(
            accent(&super::root_active_theme_for_extra_root(
                &default_theme,
                &top
            )),
            accent(&root_theme)
        );

        // Nested providers: reconcile bakes the innermost theme into the content
        // node, so the resolver must return the innermost theme too.
        let nested: Element = ThemeProvider::new(root_theme.clone())
            .child(ThemeProvider::new(inner_theme.clone()).child(Text::new("root")))
            .into();
        assert_eq!(
            accent(&super::root_active_theme_for_extra_root(
                &default_theme,
                &nested
            )),
            accent(&inner_theme)
        );

        // A node-creating wrapper (Frame) stops the walk before any nested
        // provider, matching the Frame node's inherited (default) active theme.
        let framed: Element = Frame::new()
            .child(ThemeProvider::new(inner_theme.clone()).child(Text::new("root")))
            .into();
        assert_eq!(
            accent(&super::root_active_theme_for_extra_root(
                &default_theme,
                &framed
            )),
            accent(&default_theme)
        );
    }

    #[derive(Clone)]
    enum ChildMsg {
        Increment,
    }

    #[derive(Clone)]
    struct ChildComponent {
        link_slot: Rc<RefCell<Option<Link<ChildMsg>>>>,
        view_count: Rc<Cell<usize>>,
    }

    impl Component for ChildComponent {
        type Message = ChildMsg;
        type Properties = ();
        type State = usize;

        fn create_state(&self, _props: &Self::Properties) -> Self::State {
            0
        }

        fn init(&mut self, ctx: &mut Context<Self>) -> Update {
            *self.link_slot.borrow_mut() = Some(ctx.link().clone());
            Update::none()
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            self.view_count.set(self.view_count.get() + 1);
            Text::new(format!("child:{}", ctx.state)).into()
        }

        fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
            match msg {
                ChildMsg::Increment => {
                    ctx.state += 1;
                    Update::full()
                }
            }
        }
    }

    struct RootComponent {
        child_link_slot: Rc<RefCell<Option<Link<ChildMsg>>>>,
        root_view_count: Rc<Cell<usize>>,
        child_view_count: Rc<Cell<usize>>,
    }

    struct OverlayRootComponent {
        child_link_slot: Rc<RefCell<Option<Link<ChildMsg>>>>,
        root_view_count: Rc<Cell<usize>>,
        child_view_count: Rc<Cell<usize>>,
    }

    #[derive(Clone)]
    enum CommitMsg {
        Plain,
        WithComponent,
    }

    #[derive(Clone)]
    enum DevToolsControlMsg {
        Show,
        Hide,
        Toggle,
    }

    struct CommitProbe;

    struct CommitComponent;

    struct DevToolsControlProbe;

    struct ExtraRootThemeProbe;

    #[derive(Clone)]
    struct DynamicRootThemeProbe {
        accent_fg: Rc<Cell<Color>>,
    }

    impl Component for RootComponent {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn view(&self, _ctx: &Context<Self>) -> Element {
            self.root_view_count.set(self.root_view_count.get() + 1);
            crate::child(
                {
                    let child_link_slot = Rc::clone(&self.child_link_slot);
                    let child_view_count = Rc::clone(&self.child_view_count);
                    move || ChildComponent {
                        link_slot: Rc::clone(&child_link_slot),
                        view_count: Rc::clone(&child_view_count),
                    }
                },
                (),
            )
            .key("child")
        }

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }
    }

    impl Component for OverlayRootComponent {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn view(&self, _ctx: &Context<Self>) -> Element {
            self.root_view_count.set(self.root_view_count.get() + 1);
            Modal::new()
                .title("Overlay")
                .child(
                    crate::child(
                        {
                            let child_link_slot = Rc::clone(&self.child_link_slot);
                            let child_view_count = Rc::clone(&self.child_view_count);
                            move || ChildComponent {
                                link_slot: Rc::clone(&child_link_slot),
                                view_count: Rc::clone(&child_view_count),
                            }
                        },
                        (),
                    )
                    .key("overlay-child"),
                )
                .key("overlay-modal")
        }

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }
    }

    impl Component for CommitProbe {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn view(&self, _ctx: &Context<Self>) -> Element {
            Text::new("probe").into()
        }
    }

    impl Component for ExtraRootThemeProbe {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn view(&self, _ctx: &Context<Self>) -> Element {
            Frame::new()
                .border(true)
                .tab_titles(["Stats", "Logs"])
                .active_tab(1)
                .child(Input::new("logs").border(true))
                .into()
        }
    }

    impl Component for DynamicRootThemeProbe {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn view(&self, _ctx: &Context<Self>) -> Element {
            let theme = Theme::default().accent(Style::new().fg(self.accent_fg.get()));
            ThemeProvider::new(theme).child(Text::new("root")).into()
        }
    }

    impl Component for CommitComponent {
        type Message = CommitMsg;
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
            match msg {
                CommitMsg::Plain => ctx.append_transcript_element(Text::new("committed")),
                CommitMsg::WithComponent => ctx.append_transcript_element(
                    crate::widgets::Frame::new().child(crate::child(|| CommitProbe, ())),
                ),
            }
            Update::full()
        }

        fn view(&self, _ctx: &Context<Self>) -> Element {
            Text::new("root").into()
        }
    }

    impl Component for DevToolsControlProbe {
        type Message = DevToolsControlMsg;
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
            match msg {
                DevToolsControlMsg::Show => ctx.show_devtools(),
                DevToolsControlMsg::Hide => ctx.hide_devtools(),
                DevToolsControlMsg::Toggle => ctx.toggle_devtools(),
            }
            Update::none()
        }

        fn view(&self, _ctx: &Context<Self>) -> Element {
            Text::new("root").into()
        }
    }

    fn collect_texts(element: &Element, out: &mut Vec<String>) {
        if let ElementKind::Text(text) = &element.kind {
            out.push(text.plain_content());
        }
        for child in element.kind.children() {
            collect_texts(child, out);
        }
    }

    struct BubbleLeaf {
        calls: Rc<RefCell<Vec<&'static str>>>,
        handled: bool,
    }

    impl Component for BubbleLeaf {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn on_key(&mut self, _key: KeyEvent, _ctx: &mut Context<Self>) -> KeyUpdate {
            self.calls.borrow_mut().push("leaf");
            if self.handled {
                KeyUpdate::handled(Update::none())
            } else {
                KeyUpdate::unhandled(Update::none())
            }
        }

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn view(&self, _ctx: &Context<Self>) -> Element {
            Text::new("leaf").into()
        }
    }

    struct BubbleParent {
        calls: Rc<RefCell<Vec<&'static str>>>,
        handled: bool,
        leaf_handled: bool,
    }

    impl Component for BubbleParent {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn on_key(&mut self, _key: KeyEvent, _ctx: &mut Context<Self>) -> KeyUpdate {
            self.calls.borrow_mut().push("parent");
            if self.handled {
                KeyUpdate::handled(Update::none())
            } else {
                KeyUpdate::unhandled(Update::none())
            }
        }

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn view(&self, _ctx: &Context<Self>) -> Element {
            crate::child(
                {
                    let calls = Rc::clone(&self.calls);
                    let leaf_handled = self.leaf_handled;
                    move || BubbleLeaf {
                        calls: Rc::clone(&calls),
                        handled: leaf_handled,
                    }
                },
                (),
            )
            .key("leaf-scope")
        }
    }

    struct BubbleRoot {
        calls: Rc<RefCell<Vec<&'static str>>>,
        parent_handled: bool,
        leaf_handled: bool,
    }

    impl Component for BubbleRoot {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn on_key(&mut self, _key: KeyEvent, _ctx: &mut Context<Self>) -> KeyUpdate {
            self.calls.borrow_mut().push("root");
            KeyUpdate::unhandled(Update::none())
        }

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn view(&self, _ctx: &Context<Self>) -> Element {
            crate::child(
                {
                    let calls = Rc::clone(&self.calls);
                    let parent_handled = self.parent_handled;
                    let leaf_handled = self.leaf_handled;
                    move || BubbleParent {
                        calls: Rc::clone(&calls),
                        handled: parent_handled,
                        leaf_handled,
                    }
                },
                (),
            )
            .key("parent-scope")
        }
    }

    fn render_bubble_runtime(
        calls: Rc<RefCell<Vec<&'static str>>>,
        parent_handled: bool,
        leaf_handled: bool,
    ) -> RuntimeCore<BubbleRoot> {
        let mut runtime = RuntimeCore::new_test(
            BubbleRoot {
                calls,
                parent_handled,
                leaf_handled,
            },
            (),
            Rect::default(),
            Theme::default(),
            SurfaceMode::Fullscreen,
            Rc::new(Cell::new(false)),
        );
        runtime.init();
        runtime.render_element(
            Rect {
                x: 0,
                y: 0,
                w: 40,
                h: 8,
            },
            None,
            None,
            None,
        );
        runtime
    }

    fn bubble_key_event() -> KeyEvent {
        KeyEvent::new(KeyCode::Char('k'), KeyMods::default())
    }

    #[test]
    fn bubble_key_none_focus_uses_deepest_scope_chain() {
        let calls = Rc::new(RefCell::new(Vec::new()));
        let mut runtime = render_bubble_runtime(Rc::clone(&calls), false, false);

        let bubble = runtime.bubble_key(None, None, bubble_key_event());

        assert!(!bubble.handled);
        assert_eq!(calls.borrow().as_slice(), ["leaf", "parent", "root"]);
    }

    #[test]
    fn bubble_key_stops_at_handled_intermediate_scope() {
        let calls = Rc::new(RefCell::new(Vec::new()));
        let mut runtime = render_bubble_runtime(Rc::clone(&calls), true, false);

        let bubble = runtime.bubble_key(None, None, bubble_key_event());

        assert!(bubble.handled);
        assert_eq!(calls.borrow().as_slice(), ["leaf", "parent"]);
    }

    #[test]
    fn bubble_key_none_focus_uses_focused_key_scope_before_deepest_fallback() {
        let calls = Rc::new(RefCell::new(Vec::new()));
        let mut runtime = render_bubble_runtime(Rc::clone(&calls), false, false);

        let focused_key = Key::from("parent-scope");
        let bubble = runtime.bubble_key(None, Some(&focused_key), bubble_key_event());

        assert!(!bubble.handled);
        assert_eq!(calls.borrow().as_slice(), ["parent", "root"]);
    }

    #[test]
    fn refresh_cached_scopes_keeps_root_view_intact() {
        let child_link_slot = Rc::new(RefCell::new(None));
        let root_view_count = Rc::new(Cell::new(0));
        let child_view_count = Rc::new(Cell::new(0));
        let mouse_capture = Rc::new(Cell::new(true));
        let bounds = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 8,
        };

        let mut runtime = RuntimeCore::new_test(
            RootComponent {
                child_link_slot: Rc::clone(&child_link_slot),
                root_view_count: Rc::clone(&root_view_count),
                child_view_count: Rc::clone(&child_view_count),
            },
            (),
            Rect::default(),
            Theme::default(),
            SurfaceMode::Fullscreen,
            mouse_capture,
        );

        runtime.init();
        runtime.render_element(bounds, None, None, None);

        assert_eq!(root_view_count.get(), 1);
        assert_eq!(child_view_count.get(), 1);

        let child_link = child_link_slot
            .borrow()
            .clone()
            .expect("child init should publish its link");
        child_link.send(ChildMsg::Increment);

        let (scope, msg) = runtime
            .queue
            .borrow_mut()
            .pop_front()
            .expect("child message should be queued");
        assert!(!matches!(
            runtime
                .update_from_boxed(scope, msg)
                .expect("update should succeed"),
            UpdateLevel::None
        ));
        assert!(runtime.refresh_cached_scopes(&[scope], bounds, None));
        assert!(runtime.reconcile_cached_element(bounds, None, None, None));

        assert_eq!(root_view_count.get(), 1);
        assert_eq!(child_view_count.get(), 2);

        let mut texts = Vec::new();
        collect_texts(
            runtime
                .cached_expanded_element
                .as_ref()
                .expect("expanded element should be cached"),
            &mut texts,
        );
        assert_eq!(texts, vec!["child:1"]);
    }

    #[derive(Clone)]
    struct MidWrapper {
        child_link_slot: Rc<RefCell<Option<Link<ChildMsg>>>>,
        child_view_count: Rc<Cell<usize>>,
        wrapper_view_count: Rc<Cell<usize>>,
    }

    impl Component for MidWrapper {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn view(&self, _ctx: &Context<Self>) -> Element {
            self.wrapper_view_count
                .set(self.wrapper_view_count.get() + 1);
            Frame::new()
                .child(
                    crate::child(
                        {
                            let child_link_slot = Rc::clone(&self.child_link_slot);
                            let child_view_count = Rc::clone(&self.child_view_count);
                            move || ChildComponent {
                                link_slot: Rc::clone(&child_link_slot),
                                view_count: Rc::clone(&child_view_count),
                            }
                        },
                        (),
                    )
                    .key("deep-child"),
                )
                .into()
        }

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }
    }

    struct RootWithMidWrapper {
        child_link_slot: Rc<RefCell<Option<Link<ChildMsg>>>>,
        root_view_count: Rc<Cell<usize>>,
        child_view_count: Rc<Cell<usize>>,
        wrapper_view_count: Rc<Cell<usize>>,
    }

    impl Component for RootWithMidWrapper {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn view(&self, _ctx: &Context<Self>) -> Element {
            self.root_view_count.set(self.root_view_count.get() + 1);
            crate::child(
                {
                    let child_link_slot = Rc::clone(&self.child_link_slot);
                    let child_view_count = Rc::clone(&self.child_view_count);
                    let wrapper_view_count = Rc::clone(&self.wrapper_view_count);
                    move || MidWrapper {
                        child_link_slot: Rc::clone(&child_link_slot),
                        child_view_count: Rc::clone(&child_view_count),
                        wrapper_view_count: Rc::clone(&wrapper_view_count),
                    }
                },
                (),
            )
            .key("mid-wrapper")
        }

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }
    }

    #[test]
    fn refresh_cached_scopes_survives_nonmemoized_intermediate_ancestor() {
        let child_link_slot = Rc::new(RefCell::new(None));
        let root_view_count = Rc::new(Cell::new(0));
        let child_view_count = Rc::new(Cell::new(0));
        let wrapper_view_count = Rc::new(Cell::new(0));
        let mouse_capture = Rc::new(Cell::new(true));
        let bounds = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 10,
        };

        let mut runtime = RuntimeCore::new_test(
            RootWithMidWrapper {
                child_link_slot: Rc::clone(&child_link_slot),
                root_view_count: Rc::clone(&root_view_count),
                child_view_count: Rc::clone(&child_view_count),
                wrapper_view_count: Rc::clone(&wrapper_view_count),
            },
            (),
            Rect::default(),
            Theme::default(),
            SurfaceMode::Fullscreen,
            mouse_capture,
        );

        runtime.init();
        runtime.render_element(bounds, None, None, None);

        assert_eq!(root_view_count.get(), 1);
        assert_eq!(wrapper_view_count.get(), 1);
        assert_eq!(child_view_count.get(), 1);

        let child_link = child_link_slot
            .borrow()
            .clone()
            .expect("child init should publish its link");
        child_link.send(ChildMsg::Increment);

        let (scope, msg) = runtime
            .queue
            .borrow_mut()
            .pop_front()
            .expect("child message should be queued");
        assert_eq!(
            runtime
                .update_from_boxed(scope, msg)
                .expect("update should succeed"),
            UpdateLevel::Full
        );

        assert!(runtime.refresh_cached_scopes(&[scope], bounds, None));
        assert!(runtime.reconcile_cached_element(bounds, None, None, None));

        assert_eq!(root_view_count.get(), 1);
        assert_eq!(wrapper_view_count.get(), 1);
        assert_eq!(child_view_count.get(), 2);

        let mut texts = Vec::new();
        collect_texts(
            runtime
                .cached_expanded_element
                .as_ref()
                .expect("expanded element should be cached"),
            &mut texts,
        );
        assert_eq!(texts, vec!["child:1"]);
    }

    /// A memoized parent with two children, so both children's refreshes splice at its scope.
    struct MemoPair {
        links: [Rc<RefCell<Option<Link<ChildMsg>>>>; 2],
        child_view_count: Rc<Cell<usize>>,
        pair_view_count: Rc<Cell<usize>>,
    }

    impl Component for MemoPair {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn memo_key(&self, _props: &Self::Properties, _ctx: &Context<Self>) -> Option<u64> {
            Some(1)
        }

        fn view(&self, _ctx: &Context<Self>) -> Element {
            self.pair_view_count.set(self.pair_view_count.get() + 1);
            let child = |key: &'static str, link_slot: &Rc<RefCell<Option<Link<ChildMsg>>>>| {
                let link_slot = Rc::clone(link_slot);
                let view_count = Rc::clone(&self.child_view_count);
                crate::child(
                    move || ChildComponent {
                        link_slot: Rc::clone(&link_slot),
                        view_count: Rc::clone(&view_count),
                    },
                    (),
                )
                .key(key)
            };
            crate::widgets::VStack::new()
                .child(child("a", &self.links[0]))
                .child(child("b", &self.links[1]))
                .into()
        }

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }
    }

    struct MemoPairRoot {
        links: [Rc<RefCell<Option<Link<ChildMsg>>>>; 2],
        child_view_count: Rc<Cell<usize>>,
        pair_view_count: Rc<Cell<usize>>,
    }

    impl Component for MemoPairRoot {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn view(&self, _ctx: &Context<Self>) -> Element {
            let links = self.links.clone();
            let child_view_count = Rc::clone(&self.child_view_count);
            let pair_view_count = Rc::clone(&self.pair_view_count);
            crate::child(
                move || MemoPair {
                    links: links.clone(),
                    child_view_count: Rc::clone(&child_view_count),
                    pair_view_count: Rc::clone(&pair_view_count),
                },
                (),
            )
        }

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }
    }

    /// Both children's refreshes splice at the memoized parent's scope. The second refresh starts
    /// from the parent cache the first one updated, so the one surviving splice carries both.
    #[test]
    fn refresh_cached_scopes_keeps_every_sibling_under_a_shared_memoized_ancestor() {
        let links = [Rc::new(RefCell::new(None)), Rc::new(RefCell::new(None))];
        let child_view_count = Rc::new(Cell::new(0));
        let pair_view_count = Rc::new(Cell::new(0));
        let bounds = Rect {
            x: 0,
            y: 0,
            w: 20,
            h: 4,
        };
        let mut runtime = RuntimeCore::new_test(
            MemoPairRoot {
                links: links.clone(),
                child_view_count: Rc::clone(&child_view_count),
                pair_view_count: Rc::clone(&pair_view_count),
            },
            (),
            Rect::default(),
            Theme::default(),
            SurfaceMode::Fullscreen,
            Rc::new(Cell::new(true)),
        );
        runtime.init();
        runtime.render_element(bounds, None, None, None);
        assert_eq!(child_view_count.get(), 2);

        let mut scopes = Vec::new();
        for slot in &links {
            let link = slot
                .borrow()
                .clone()
                .expect("child init should publish its link");
            link.send(ChildMsg::Increment);
            let (scope, msg) = runtime
                .queue
                .borrow_mut()
                .pop_front()
                .expect("child message should be queued");
            runtime
                .update_from_boxed(scope, msg)
                .expect("update should succeed");
            scopes.push(scope);
        }

        assert!(runtime.refresh_cached_scopes(&scopes, bounds, None));
        assert_eq!(
            pair_view_count.get(),
            1,
            "the memoized parent's view is skipped"
        );
        assert_eq!(child_view_count.get(), 4);

        let texts = |runtime: &RuntimeCore<MemoPairRoot>| {
            let mut texts = Vec::new();
            collect_texts(
                runtime
                    .cached_expanded_element
                    .as_ref()
                    .expect("expanded element should be cached"),
                &mut texts,
            );
            texts
        };
        assert_eq!(texts(&runtime), ["child:1", "child:1"]);

        // A root render reuses the parent's memo cache, which must hold both refreshes too.
        runtime.render_element(bounds, None, None, None);
        assert_eq!(pair_view_count.get(), 1);
        assert_eq!(texts(&runtime), ["child:1", "child:1"]);
    }

    #[derive(Clone)]
    enum AlertMsg {
        Ask(bool),
    }

    /// A nested pane that pulses on `"alert"` while it is asked to, refreshed by layout updates.
    #[derive(Clone)]
    struct AlertPane {
        link_slot: Rc<RefCell<Option<Link<AlertMsg>>>>,
    }

    impl Component for AlertPane {
        type Message = AlertMsg;
        type Properties = ();
        type State = bool;

        fn create_state(&self, _props: &Self::Properties) -> Self::State {
            true
        }

        fn init(&mut self, ctx: &mut Context<Self>) -> Update {
            *self.link_slot.borrow_mut() = Some(ctx.link().clone());
            Update::none()
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            if !ctx.state {
                return Text::new("pane").into();
            }
            let alpha = ctx.pulsing_amount(
                "alert",
                crate::style::EffectPulse::new(0.0, 0.6)
                    .period(std::time::Duration::from_millis(1000))
                    .easing(crate::animation::Easing::Linear)
                    .frame_rate(10),
            );
            crate::widgets::EffectScope::new()
                .tint_by(Color::Red, alpha)
                .child(Text::new("pane"))
                .into()
        }

        fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
            match msg {
                AlertMsg::Ask(ask) => ctx.state = ask,
            }
            Update::render()
        }
    }

    struct AlertRoot {
        link_slot: Rc<RefCell<Option<Link<AlertMsg>>>>,
    }

    impl Component for AlertRoot {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn view(&self, _ctx: &Context<Self>) -> Element {
            let link_slot = Rc::clone(&self.link_slot);
            crate::child(
                move || AlertPane {
                    link_slot: Rc::clone(&link_slot),
                },
                (),
            )
        }

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }
    }

    /// A nested-only layout refresh closes the animation-GC cycle, and the pane's latest view
    /// decides what it owns: stop asking and the pulse is gone; ask again and it is a new pulse.
    #[test]
    fn a_nested_layout_refresh_collects_the_animations_its_view_stopped_asking_for() {
        let link_slot = Rc::new(RefCell::new(None));
        let bounds = Rect {
            x: 0,
            y: 0,
            w: 10,
            h: 1,
        };
        let mut runtime = RuntimeCore::new_test(
            AlertRoot {
                link_slot: Rc::clone(&link_slot),
            },
            (),
            Rect::default(),
            Theme::default(),
            SurfaceMode::Fullscreen,
            Rc::new(Cell::new(true)),
        );
        runtime.init();
        runtime.render_element(bounds, None, None, None);
        let link = link_slot
            .borrow()
            .clone()
            .expect("the pane published its link");
        let refresh = |runtime: &mut RuntimeCore<AlertRoot>, ask| {
            link.send(AlertMsg::Ask(ask));
            let (scope, msg) = runtime
                .queue
                .borrow_mut()
                .pop_front()
                .expect("the pane's message is queued");
            assert_eq!(
                runtime.update_from_boxed(scope, msg).unwrap(),
                UpdateLevel::Render
            );
            assert!(runtime.refresh_cached_scopes(&[scope], bounds, None));
            scope
        };
        let alert = |runtime: &RuntimeCore<AlertRoot>, scope| {
            runtime.ctx.env().animations.current_scalar(
                &crate::animation::registry::AnimationKey::new(scope, "alert"),
            )
        };

        let scope = refresh(&mut runtime, true);
        let _ = runtime.ctx.env().animations.tick(
            std::time::Duration::from_millis(100),
            runtime.ctx.env().clock.elapsed() + std::time::Duration::from_millis(300),
        );
        assert!(
            alert(&runtime, scope).is_some_and(|value| value > 0.0),
            "the pulse is under way"
        );

        refresh(&mut runtime, false);
        assert_eq!(
            alert(&runtime, scope),
            None,
            "the latest view stopped asking, so the pulse is gone"
        );

        refresh(&mut runtime, true);
        assert_eq!(
            alert(&runtime, scope),
            Some(0.0),
            "asking again starts a new pulse at from, not the old one's phase"
        );
    }

    #[test]
    fn refresh_cached_scopes_handles_root_scope_layout_refresh() {
        #[derive(Clone)]
        enum Msg {
            Bump,
        }

        struct RootLayoutProbe {
            root_view_count: Rc<Cell<usize>>,
        }

        impl Component for RootLayoutProbe {
            type Message = Msg;
            type Properties = ();
            type State = usize;

            fn create_state(&self, _props: &Self::Properties) -> Self::State {
                0
            }

            fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
                match msg {
                    Msg::Bump => {
                        ctx.state += 1;
                        Update::render()
                    }
                }
            }

            fn view(&self, ctx: &Context<Self>) -> Element {
                self.root_view_count.set(self.root_view_count.get() + 1);
                Text::new(format!("root:{}", ctx.state)).into()
            }
        }

        let root_view_count = Rc::new(Cell::new(0));
        let bounds = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 8,
        };
        let mouse_capture = Rc::new(Cell::new(true));
        let mut runtime = RuntimeCore::new_test(
            RootLayoutProbe {
                root_view_count: Rc::clone(&root_view_count),
            },
            (),
            Rect::default(),
            Theme::default(),
            SurfaceMode::Fullscreen,
            mouse_capture,
        );

        runtime.init();
        runtime.render_element(bounds, None, None, None);
        assert_eq!(root_view_count.get(), 1);

        assert_eq!(
            runtime
                .update_from_boxed(ScopeId(1), Box::new(Msg::Bump))
                .expect("root update should succeed"),
            UpdateLevel::Render
        );

        assert!(runtime.refresh_cached_scopes(&[ScopeId(1)], bounds, None));
        assert!(runtime.reconcile_cached_element(bounds, None, None, None));
        assert_eq!(root_view_count.get(), 2);

        let mut texts = Vec::new();
        collect_texts(
            runtime
                .cached_expanded_element
                .as_ref()
                .expect("expanded element should be cached"),
            &mut texts,
        );
        assert_eq!(texts, vec!["root:1"]);
    }

    #[test]
    fn refresh_cached_scopes_records_root_focus_reads() {
        #[derive(Clone)]
        enum Msg {
            Loaded,
        }

        struct LoadingThenFocus;

        impl Component for LoadingThenFocus {
            type Message = Msg;
            type Properties = ();
            type State = bool;

            fn create_state(&self, _props: &Self::Properties) -> Self::State {
                false
            }

            fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
                match msg {
                    Msg::Loaded => {
                        ctx.state = true;
                        Update::render()
                    }
                }
            }

            fn view(&self, ctx: &Context<Self>) -> Element {
                if !ctx.state {
                    return Text::new("loading").into();
                }
                let marker = if ctx.has_focus_within_key("panel") {
                    "*"
                } else {
                    " "
                };
                Text::new(marker).key("panel")
            }
        }

        let bounds = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 8,
        };
        let mut runtime = RuntimeCore::new_test(
            LoadingThenFocus,
            (),
            Rect::default(),
            Theme::default(),
            SurfaceMode::Fullscreen,
            Rc::new(Cell::new(true)),
        );
        runtime.init();
        runtime.render_element(bounds, None, None, None);
        runtime
            .update_from_boxed(ScopeId(1), Box::new(Msg::Loaded))
            .expect("root update should succeed");
        assert!(runtime.refresh_cached_scopes(&[ScopeId(1)], bounds, None));

        let moved = runtime.focus.generation() + 1;
        assert!(
            runtime.root_memo_deps.read_focus_before(moved),
            "a scoped root render must record that it read focus"
        );
    }

    #[test]
    fn refresh_cached_scopes_updates_overlay_content_without_root_rerender() {
        let child_link_slot = Rc::new(RefCell::new(None));
        let root_view_count = Rc::new(Cell::new(0));
        let child_view_count = Rc::new(Cell::new(0));
        let mouse_capture = Rc::new(Cell::new(true));
        let bounds = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 8,
        };

        let mut runtime = RuntimeCore::new_test(
            OverlayRootComponent {
                child_link_slot: Rc::clone(&child_link_slot),
                root_view_count: Rc::clone(&root_view_count),
                child_view_count: Rc::clone(&child_view_count),
            },
            (),
            Rect::default(),
            Theme::default(),
            SurfaceMode::Fullscreen,
            mouse_capture,
        );

        runtime.init();
        runtime.render_element(bounds, None, None, None);

        assert_eq!(root_view_count.get(), 1);
        assert_eq!(child_view_count.get(), 1);

        let child_link = child_link_slot
            .borrow()
            .clone()
            .expect("child init should publish its link");
        child_link.send(ChildMsg::Increment);

        let (scope, msg) = runtime
            .queue
            .borrow_mut()
            .pop_front()
            .expect("child message should be queued");
        assert!(!matches!(
            runtime
                .update_from_boxed(scope, msg)
                .expect("update should succeed"),
            UpdateLevel::None
        ));
        assert!(runtime.refresh_cached_scopes(&[scope], bounds, None));
        assert!(runtime.reconcile_cached_element(bounds, None, None, None));

        assert_eq!(root_view_count.get(), 1);
        assert_eq!(child_view_count.get(), 2);

        let mut texts = Vec::new();
        collect_texts(
            runtime
                .cached_expanded_element
                .as_ref()
                .expect("expanded element should be cached"),
            &mut texts,
        );
        assert_eq!(texts, vec!["child:1"]);
    }

    #[test]
    fn commit_queues_plain_widget_subtrees_in_inline_mode() {
        let mouse_capture = Rc::new(Cell::new(true));
        let mut runtime = RuntimeCore::new_test_transcript(
            CommitComponent,
            (),
            Rect::default(),
            Theme::default(),
            mouse_capture,
        );

        assert!(!matches!(
            runtime
                .update_from_boxed(crate::callback::ScopeId(1), Box::new(CommitMsg::Plain))
                .expect("update should succeed"),
            UpdateLevel::None
        ));

        let commits = runtime.take_pending_transcript_entries();
        assert_eq!(commits.len(), 1);
        assert!(matches!(commits.front(), Some(TranscriptEntry::Element(_))));
    }

    #[test]
    fn commit_rejects_subtrees_that_still_contain_components() {
        let mouse_capture = Rc::new(Cell::new(true));
        let mut runtime = RuntimeCore::new_test_transcript(
            CommitComponent,
            (),
            Rect::default(),
            Theme::default(),
            mouse_capture,
        );

        assert!(!matches!(
            runtime
                .update_from_boxed(
                    crate::callback::ScopeId(1),
                    Box::new(CommitMsg::WithComponent),
                )
                .expect("update should succeed"),
            UpdateLevel::None
        ));

        assert!(runtime.take_pending_transcript_entries().is_empty());
    }

    #[test]
    fn transcript_replay_document_orders_history_before_live_viewport() {
        #[derive(Clone)]
        enum Msg {
            Seed,
            SetLive(&'static str),
        }

        struct ReplayProbe;

        impl Component for ReplayProbe {
            type Message = Msg;
            type Properties = ();
            type State = String;

            fn create_state(&self, _props: &Self::Properties) -> Self::State {
                "initial".to_string()
            }

            fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
                match msg {
                    Msg::Seed => {
                        ctx.append_transcript_lines(["line-a", "line-b"]);
                        ctx.append_transcript_element(Text::new("elem-1"));
                    }
                    Msg::SetLive(label) => {
                        ctx.state.clear();
                        ctx.state.push_str(label);
                    }
                }
                Update::full()
            }

            fn view(&self, ctx: &Context<Self>) -> Element {
                Text::new(format!("live:{}", ctx.state)).into()
            }
        }

        fn summarize(entry: &TranscriptEntry) -> String {
            match entry {
                TranscriptEntry::Lines(lines) => {
                    let joined = lines
                        .iter()
                        .map(|line| line.plain_content().into_owned())
                        .collect::<Vec<_>>()
                        .join("|");
                    format!("lines:{joined}")
                }
                TranscriptEntry::Element(element) => {
                    let mut texts = Vec::new();
                    collect_texts(element, &mut texts);
                    format!("element:{}", texts.join("|"))
                }
            }
        }

        let bounds = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 8,
        };
        let mouse_capture = Rc::new(Cell::new(true));
        let mut runtime = RuntimeCore::new_test_transcript(
            ReplayProbe,
            (),
            bounds,
            Theme::default(),
            mouse_capture,
        );
        runtime.init();
        runtime.render_element(bounds, None, None, None);

        assert!(!matches!(
            runtime
                .update_from_boxed(crate::callback::ScopeId(1), Box::new(Msg::Seed))
                .expect("seed transcript history"),
            UpdateLevel::None
        ));
        assert!(!matches!(
            runtime
                .update_from_boxed(crate::callback::ScopeId(1), Box::new(Msg::SetLive("after")))
                .expect("update live viewport"),
            UpdateLevel::None
        ));
        runtime.render_element(bounds, None, None, None);

        assert_eq!(
            runtime
                .transcript_replay_document(false)
                .iter()
                .map(summarize)
                .collect::<Vec<_>>(),
            vec!["lines:line-a|line-b", "element:elem-1"]
        );
        assert_eq!(
            runtime
                .transcript_replay_document(true)
                .iter()
                .map(summarize)
                .collect::<Vec<_>>(),
            vec![
                "lines:line-a|line-b".to_string(),
                "element:elem-1".to_string(),
                "element:live:after".to_string(),
            ]
        );
    }

    #[test]
    fn context_devtools_visibility_requests_are_recorded() {
        let mouse_capture = Rc::new(Cell::new(true));
        let mut runtime = RuntimeCore::new_test(
            DevToolsControlProbe,
            (),
            Rect::default(),
            Theme::default(),
            SurfaceMode::Fullscreen,
            mouse_capture,
        );

        std::assert_matches!(
            runtime
                .update_from_boxed(
                    crate::callback::ScopeId(1),
                    Box::new(DevToolsControlMsg::Show)
                )
                .expect("show request should succeed"),
            UpdateLevel::None
        );
        std::assert_matches!(
            runtime.ctx.take_devtools_request(),
            Some(crate::core::runtime_env::DevToolsRequest::Show)
        );

        std::assert_matches!(
            runtime
                .update_from_boxed(
                    crate::callback::ScopeId(1),
                    Box::new(DevToolsControlMsg::Hide)
                )
                .expect("hide request should succeed"),
            UpdateLevel::None
        );
        std::assert_matches!(
            runtime.ctx.take_devtools_request(),
            Some(crate::core::runtime_env::DevToolsRequest::Hide)
        );

        std::assert_matches!(
            runtime
                .update_from_boxed(
                    crate::callback::ScopeId(1),
                    Box::new(DevToolsControlMsg::Toggle),
                )
                .expect("toggle request should succeed"),
            UpdateLevel::None
        );
        std::assert_matches!(
            runtime.ctx.take_devtools_request(),
            Some(crate::core::runtime_env::DevToolsRequest::Toggle)
        );
    }

    #[test]
    fn extra_root_elements_receive_theme_provider_styling() {
        let bounds = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 8,
        };
        let theme = Theme::default();
        let mouse_capture = Rc::new(Cell::new(true));
        let mut runtime = RuntimeCore::new_test(
            CommitProbe,
            (),
            bounds,
            theme.clone(),
            SurfaceMode::Fullscreen,
            mouse_capture,
        );

        runtime.init();
        runtime.extra_root_element = Some(crate::child(|| ExtraRootThemeProbe, ()));
        runtime.render_element(bounds, None, None, None);

        let frame = runtime
            .tree
            .iter()
            .find_map(|node| match &node.kind {
                NodeKind::Frame(frame) => Some((node, frame)),
                _ => None,
            })
            .expect("extra root frame should exist");
        assert_eq!(
            crate::style::resolve::resolve_accent_style(
                frame.0.active_theme(),
                frame.1.active_tab_style
            )
            .fg,
            theme.accent.fg
        );
        assert_eq!(
            crate::style::resolve::resolve_muted_style(
                frame.0.active_theme(),
                frame.1.inactive_tab_style
            )
            .fg,
            theme.muted.fg.or(theme.primary.fg)
        );
        assert_eq!(
            frame
                .1
                .focus_style()
                .or(Some(Style::default()))
                .map(|style| {
                    crate::style::resolve::resolve_slot(
                        frame.0.active_theme(),
                        crate::style::ThemeRole::Focus,
                        &crate::style::StyleSlot::Extend(style),
                    )
                })
                .and_then(|style| style.fg),
            theme.focus.fg
        );

        let input = runtime
            .tree
            .iter()
            .find_map(|node| match &node.kind {
                NodeKind::Input(input) => Some((node, input)),
                _ => None,
            })
            .expect("extra root input should exist");
        assert_eq!(
            crate::style::resolve::resolve_base_style(input.0.active_theme(), input.1.style).fg,
            theme.primary.fg
        );
        assert_eq!(
            crate::style::resolve_slot(
                input.0.active_theme(),
                crate::style::ThemeRole::Focus,
                &input.1.focus_style,
            )
            .fg,
            theme.focus.fg
        );
    }

    #[test]
    fn extra_root_elements_follow_live_root_theme_provider_changes() {
        let bounds = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 8,
        };
        let accent_fg = Rc::new(Cell::new(Color::Rgb(10, 20, 30)));
        let mouse_capture = Rc::new(Cell::new(true));
        let mut runtime = RuntimeCore::new_test(
            DynamicRootThemeProbe {
                accent_fg: Rc::clone(&accent_fg),
            },
            (),
            bounds,
            Theme::default(),
            SurfaceMode::Fullscreen,
            mouse_capture,
        );

        runtime.init();
        runtime.extra_root_element = Some(crate::child(|| ExtraRootThemeProbe, ()));
        runtime.render_element(bounds, None, None, None);

        accent_fg.set(Color::Rgb(40, 50, 60));
        runtime.render_element(bounds, None, None, None);
        assert_eq!(runtime.ctx.theme(), runtime.theme);

        let frame = runtime
            .tree
            .iter()
            .find_map(|node| match &node.kind {
                NodeKind::Frame(frame) => Some((node, frame)),
                _ => None,
            })
            .expect("extra root frame should exist");
        assert_eq!(
            crate::style::resolve::resolve_accent_style(
                frame.0.active_theme(),
                frame.1.active_tab_style
            )
            .fg,
            Some(crate::style::Paint::Solid(Color::Rgb(40, 50, 60)))
        );
    }

    #[test]
    fn transcript_history_snapshot_preserves_line_styles() {
        #[derive(Clone)]
        enum Msg {
            SeedStyled,
        }

        struct StyledProbe;

        impl Component for StyledProbe {
            type Message = Msg;
            type Properties = ();
            type State = ();

            fn create_state(&self, _props: &Self::Properties) -> Self::State {}

            fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
                match msg {
                    Msg::SeedStyled => {
                        let styled = RichText::new().span(
                            Span::new("styled-line")
                                .style(Style::new().fg(Color::Rgb(12, 200, 120))),
                        );
                        ctx.append_transcript_lines([styled]);
                    }
                }
                Update::full()
            }

            fn view(&self, _ctx: &Context<Self>) -> Element {
                Text::new("live").into()
            }
        }

        let bounds = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 8,
        };
        let mouse_capture = Rc::new(Cell::new(true));
        let mut runtime = RuntimeCore::new_test_transcript(
            StyledProbe,
            (),
            bounds,
            Theme::default(),
            mouse_capture,
        );
        runtime.init();

        assert!(!matches!(
            runtime
                .update_from_boxed(crate::callback::ScopeId(1), Box::new(Msg::SeedStyled))
                .expect("append styled transcript line"),
            UpdateLevel::None
        ));

        let snapshot = runtime.transcript_history_snapshot();
        assert_eq!(snapshot.len(), 1);
        assert!(matches!(
            snapshot.first(),
            Some(TranscriptEntry::Lines(lines))
                if lines.len() == 1
                    && lines[0].spans.len() == 1
                    && lines[0].spans[0].content.as_ref() == "styled-line"
                    && lines[0].spans[0].style.fg == Some(Color::Rgb(12, 200, 120).into())));
    }

    #[test]
    fn inline_transcript_append_rejects_component_nodes() {
        super::assert_inline_transcript_append_rejects_component_nodes();
    }
}
