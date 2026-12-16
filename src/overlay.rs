use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;
use web_time::Instant;

use crate::animation::{Transition, VisibilityAnimation, VisibilityAnimationState};
use crate::callback::Callback;
use crate::core::element::{Element, Key};
use crate::core::node::{NodeId, WidgetNode};
use crate::style::{Length, OverlayChrome, Padding, Style};
use crate::widgets::{Toast, ToastCopyAffordance};

/// Controls whether overlay-like widget content renders at the root or inline.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum OverlayScope {
    /// Render at root level using the overlay pipeline.
    #[default]
    RootPortal,
    /// Render inline at the declaration location inside the normal tree.
    Local,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
/// Unique identifier for an overlay entry.
pub struct OverlayId(u64);

impl OverlayId {
    pub(crate) fn value(self) -> u64 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum OverlayLayer {
    Modal = 0,
    Popover = 1,
    Toast = 2,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum PointerCapture {
    #[default]
    None,
    RectOnly,
    BackdropFullScreen,
}

/// Toast positioning on screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ToastPlacement {
    /// Top-left corner.
    TopStart,
    /// Top-center.
    TopCenter,
    /// Top-right corner.
    TopEnd,
    /// Bottom-left corner.
    BottomStart,
    /// Bottom-center.
    BottomCenter,
    /// Bottom-right corner (default).
    #[default]
    BottomEnd,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DismissPolicy {
    None,
    #[default]
    ClickOutside,
    ClickInside,
    ClickOutsideOrEscape,
    Escape,
    ClickOutsidePassthroughEscape,
    PassthroughEscape,
}

impl DismissPolicy {
    pub(crate) fn dismiss_on_click_inside(self) -> bool {
        matches!(self, Self::ClickInside)
    }

    pub(crate) fn dismiss_on_click_outside(self) -> bool {
        matches!(
            self,
            Self::ClickOutside | Self::ClickOutsideOrEscape | Self::ClickOutsidePassthroughEscape
        )
    }

    pub(crate) fn dismiss_on_escape(self) -> bool {
        matches!(self, Self::Escape | Self::ClickOutsideOrEscape)
    }

    pub(crate) fn escape_passthrough(self) -> bool {
        matches!(
            self,
            Self::ClickOutsidePassthroughEscape | Self::PassthroughEscape
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum OverlayPlacement {
    Center {
        /// Height to reserve when centering vertically, instead of the content's own height.
        /// The content is top-aligned within that reserved band, so its top edge stays fixed
        /// as it grows and shrinks (e.g. a filtering command palette). Content taller than the
        /// band keeps the same top edge and extends past the band's bottom; `max_height` is
        /// what bounds it. Without this, the overlay centers by its actual height and a
        /// shrinking modal drifts toward the middle.
        reserve_height: Option<Length>,
    },
    Stacked {
        placement: ToastPlacement,
        gap: u16,
        margin: Padding,
    },
}

#[derive(Clone)]
pub(crate) struct Portal {
    pub(crate) layer: OverlayLayer,
    pub(crate) content: Box<Element>,
    pub(crate) placement: OverlayPlacement,
    pub(crate) dismiss_policy: DismissPolicy,
    pub(crate) on_close: Option<Callback<()>>,
    pub(crate) backdrop: Option<Style>,
    pub(crate) backdrop_spotlight: Vec<Key>,
    pub(crate) chrome: Option<OverlayChrome>,
    pub(crate) captures_focus: bool,
    pub(crate) auto_focus: bool,
    pub(crate) captures_pointer: PointerCapture,
    pub(crate) animation: Option<VisibilityAnimation>,
}

#[derive(Clone)]
pub(crate) struct PortalNode {
    pub(crate) content: Box<NodeId>,
    pub(crate) presentation: PortalPresentation,
    pub(crate) animation: Option<VisibilityAnimationState>,
}

#[derive(Clone)]
pub(crate) struct PortalPresentation {
    pub layer: OverlayLayer,
    pub dismiss_policy: DismissPolicy,
    pub on_close: Option<Callback<()>>,
    pub backdrop: Option<Style>,
    pub backdrop_spotlight: Vec<Key>,
    pub chrome: Option<OverlayChrome>,
    pub captures_focus: bool,
    pub auto_focus: bool,
    pub captures_pointer: PointerCapture,
}

impl From<&Portal> for PortalPresentation {
    fn from(portal: &Portal) -> Self {
        Self {
            layer: portal.layer,
            dismiss_policy: portal.dismiss_policy,
            on_close: portal.on_close.clone(),
            backdrop: portal.backdrop,
            backdrop_spotlight: portal.backdrop_spotlight.clone(),
            chrome: portal.chrome,
            captures_focus: portal.captures_focus,
            auto_focus: portal.auto_focus,
            captures_pointer: portal.captures_pointer,
        }
    }
}

impl WidgetNode for PortalNode {}

impl crate::layout::hash::LayoutHash for Portal {
    fn layout_hash(
        &self,
        hasher: &mut impl std::hash::Hasher,
        recurse: &dyn Fn(&Element) -> Option<u64>,
    ) -> Option<()> {
        use std::hash::Hash;
        self.layer.hash(hasher);
        self.captures_focus.hash(hasher);
        self.auto_focus.hash(hasher);
        self.captures_pointer.hash(hasher);
        recurse(self.content.as_ref())?.hash(hasher);
        Some(())
    }
}

#[derive(Clone)]
pub(crate) struct OverlayEntry {
    pub(crate) id: OverlayId,
    pub(crate) order: u64,
    pub(crate) layer: OverlayLayer,
    pub(crate) content: Element,
    pub(crate) placement: OverlayPlacement,
    pub(crate) dismiss_policy: DismissPolicy,
    pub(crate) on_dismiss: Option<Callback<()>>,
    pub(crate) on_click: Option<Callback<()>>,
    pub(crate) created_at: Instant,
    pub(crate) timeout: Option<Duration>,
    pub(crate) captures_focus: bool,
    pub(crate) auto_focus: bool,
    pub(crate) backdrop: Option<Style>,
    pub(crate) backdrop_spotlight: Vec<Key>,
    pub(crate) chrome: Option<OverlayChrome>,
    pub(crate) captures_pointer: PointerCapture,
    pub(crate) animation: VisibilityAnimation,
    pub(crate) opacity_transition: Option<Transition<f32>>,
    transition_tick_at: Option<Instant>,
    pub(crate) pending_dismiss: bool,
    pub(crate) copy_text: Option<Arc<str>>,
    pub(crate) copy_zone_right_padding: Option<u16>,
    pub(crate) copy_feedback_until: Option<Instant>,
    hover_remaining: Option<Duration>,
}

impl OverlayEntry {
    pub(crate) fn opacity(&self) -> f32 {
        self.opacity_transition
            .as_ref()
            .map(Transition::current)
            .unwrap_or(if self.pending_dismiss { 0.0 } else { 1.0 })
            .clamp(0.0, 1.0)
    }

    pub(crate) fn animation_context(&self) -> crate::animation::VisibilityAnimationContext {
        use crate::animation::{VisibilityAnimationContext, VisibilityAnimationPhase};
        let phase = if self.pending_dismiss {
            VisibilityAnimationPhase::Exiting
        } else if self.opacity_transition.is_some() {
            VisibilityAnimationPhase::Entering
        } else {
            VisibilityAnimationPhase::Visible
        };
        VisibilityAnimationContext::new(self.opacity(), phase)
    }

    pub(crate) fn copy_feedback_active(&self) -> bool {
        self.copy_feedback_until.is_some()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct TickResult {
    pub(crate) dirty: bool,
    pub(crate) transition_only: bool,
    pub(crate) has_active_transitions: bool,
}

pub(crate) struct OverlayManager {
    pub(crate) motion: crate::MotionPreference,
    clock: crate::core::runtime_env::SessionClock,
    entries: Vec<OverlayEntry>,
    next_id: u64,
    generation: u64,
    inline_mode: bool,
    toast_placement: ToastPlacement,
    toast_gap: u16,
    toast_margin: Padding,
}

impl OverlayManager {
    #[cfg(test)]
    pub(crate) fn new() -> Self {
        Self::with_clock(crate::core::runtime_env::SessionClock::new(
            crate::automation::ClockMode::Realtime,
        ))
    }

    pub(crate) fn with_clock(clock: crate::core::runtime_env::SessionClock) -> Self {
        Self {
            clock,
            motion: Default::default(),
            entries: Vec::new(),
            next_id: 0,
            generation: 0,
            inline_mode: false,
            toast_placement: ToastPlacement::BottomEnd,
            toast_gap: 1,
            toast_margin: Padding::BORDER,
        }
    }

    fn now(&self) -> Instant {
        self.clock.now()
    }

    fn begin_dismiss(entry: &mut OverlayEntry, now: Instant) -> bool {
        if entry.pending_dismiss {
            return false;
        }
        let opacity = entry.opacity();
        entry.pending_dismiss = true;
        entry.opacity_transition = Some(Transition::new(
            opacity,
            0.0,
            entry.animation.exit.duration,
            entry.animation.exit.easing,
        ));
        entry.transition_tick_at = Some(now);
        true
    }

    /// Monotonically increasing counter bumped on every mutation to `entries`.
    /// Callers can cache a clone of the entries and skip re-cloning while the
    /// generation stays the same.
    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    fn bump_generation(&mut self) {
        self.generation = self.generation.wrapping_add(1);
    }

    fn allocate_id(&mut self) -> OverlayId {
        let id = OverlayId(self.next_id);
        self.next_id = self.next_id.wrapping_add(1);
        id
    }

    pub(crate) fn set_inline_mode(&mut self, inline_mode: bool) {
        self.inline_mode = inline_mode;
        if inline_mode && !self.entries.is_empty() {
            self.entries.clear();
            self.bump_generation();
        }
    }

    pub(crate) fn entries(&self) -> &[OverlayEntry] {
        &self.entries
    }

    /// Static overlays only wake for expiration or the end of copy feedback.
    pub(crate) fn next_expiration(&self) -> Option<Instant> {
        self.entries
            .iter()
            .filter_map(|entry| {
                let expiration = entry
                    .timeout
                    .filter(|_| entry.hover_remaining.is_none())
                    .and_then(|timeout| entry.created_at.checked_add(timeout));
                expiration
                    .into_iter()
                    .chain(entry.copy_feedback_until)
                    .min()
            })
            .min()
    }

    pub(crate) fn has_active_transitions(&self) -> bool {
        self.entries
            .iter()
            .any(|entry| entry.opacity_transition.is_some())
    }

    /// Whether a running transition moves an overlay, which needs a finer cadence than a fade to
    /// read as motion rather than as steps.
    pub(crate) fn has_active_motion(&self) -> bool {
        self.entries
            .iter()
            .any(|entry| entry.opacity_transition.is_some() && entry.animation.slides())
    }

    pub(crate) fn push(&mut self, mut entry: OverlayEntry) -> OverlayId {
        let now = self.now();
        let id = self.allocate_id();
        if self.inline_mode {
            return id;
        }
        entry.id = id;
        entry.order = id.value();
        entry.created_at = now;
        entry.pending_dismiss = false;
        entry.opacity_transition = self.motion.full().then(|| {
            Transition::new(
                0.0,
                1.0,
                entry.animation.enter.duration,
                entry.animation.enter.easing,
            )
        });
        entry.transition_tick_at = self.motion.full().then_some(entry.created_at);
        self.entries.push(entry);
        self.bump_generation();
        id
    }

    pub(crate) fn dismiss(&mut self, id: OverlayId) -> bool {
        if !self.motion.full() {
            return self.dismiss_immediately(id);
        }
        let now = self.now();
        if let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == id) {
            let changed = Self::begin_dismiss(entry, now);
            if changed {
                self.bump_generation();
            }
            return true;
        }
        false
    }

    pub(crate) fn dismiss_immediately(&mut self, id: OverlayId) -> bool {
        let Some(index) = self.entries.iter().position(|entry| entry.id == id) else {
            return false;
        };
        let mut entry = self.entries.remove(index);
        if let Some(callback) = entry.on_dismiss.take() {
            callback.emit(());
        }
        self.bump_generation();
        true
    }

    /// Restart an entry's dismissal countdown in place, leaving everything the renderer reads
    /// untouched: no new `order`, no replayed enter transition, and no generation bump.
    ///
    /// `created_at` feeds only the expiry check in [`Self::tick`], which reads `self.entries`
    /// directly, so a cached overlay snapshot holding the previous value stays correct to render
    /// from. That is what makes a renew free: the toast looks identical, it just lives longer.
    ///
    /// Returns `false` when the toast is gone or already fading, since neither can be extended -
    /// callers that still want it on screen must push a fresh one.
    pub(crate) fn renew(&mut self, id: OverlayId) -> bool {
        let now = self.now();
        let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == id) else {
            return false;
        };
        if entry.pending_dismiss {
            return false;
        }
        entry.created_at = now;
        if entry.hover_remaining.is_some() {
            entry.hover_remaining = entry.timeout;
        }
        true
    }

    pub(crate) fn set_hovered_toast(&mut self, hovered: Option<OverlayId>) -> bool {
        let now = self.now();
        let mut dirty = false;

        for entry in &mut self.entries {
            if entry.layer != OverlayLayer::Toast {
                continue;
            }

            let should_hover = Some(entry.id) == hovered;
            if should_hover && entry.hover_remaining.is_none() {
                let remaining = if entry.pending_dismiss {
                    // A toast caught during its exit gets a short grace period after the pointer
                    // leaves instead of disappearing immediately or restarting its full lifetime.
                    entry
                        .timeout
                        .map(|timeout| timeout.min(Duration::from_secs(1)))
                } else {
                    entry
                        .timeout
                        .map(|timeout| timeout.saturating_sub(now.duration_since(entry.created_at)))
                };
                entry.hover_remaining = remaining;

                if entry.pending_dismiss {
                    let opacity = entry.opacity();
                    entry.pending_dismiss = false;
                    entry.opacity_transition = Some(Transition::new(
                        opacity,
                        1.0,
                        entry.animation.enter.duration,
                        entry.animation.enter.easing,
                    ));
                    entry.transition_tick_at = Some(now);
                    dirty = true;
                }
            } else if !should_hover
                && let Some(remaining) = entry.hover_remaining.take()
                && let Some(timeout) = entry.timeout
            {
                entry.created_at = now
                    .checked_sub(timeout.saturating_sub(remaining))
                    .unwrap_or(now);
            }
        }

        if dirty {
            self.bump_generation();
        }
        dirty
    }

    pub(crate) fn tick_at(&mut self, now: Instant) -> TickResult {
        let mut result = TickResult::default();
        let mut structural_dirty = false;
        let mut transition_dirty = false;

        self.entries.retain_mut(|entry| {
            if !entry.pending_dismiss && entry.hover_remaining.is_none() {
                let expired = entry
                    .timeout
                    .map(|timeout| now.duration_since(entry.created_at) >= timeout)
                    .unwrap_or(false);
                if expired {
                    if !self.motion.full() {
                        if let Some(cb) = entry.on_dismiss.take() {
                            cb.emit(());
                        }
                        structural_dirty = true;
                        return false;
                    }
                    structural_dirty |= Self::begin_dismiss(entry, now);
                }
            }

            if let Some(deadline) = entry.copy_feedback_until {
                if now >= deadline {
                    entry.copy_feedback_until = None;
                    structural_dirty = true;
                } else {
                    result.has_active_transitions = true;
                }
            }

            if let Some(transition) = entry.opacity_transition.as_mut() {
                let delta = entry
                    .transition_tick_at
                    .replace(now)
                    .map_or(Duration::ZERO, |last| now.saturating_duration_since(last));
                let before = transition.current();
                let complete = transition.tick(delta);
                let after = transition.current();
                if (after - before).abs() > f32::EPSILON {
                    if entry.animation.paints_effect() || after <= f32::EPSILON {
                        structural_dirty = true;
                    } else {
                        transition_dirty = true;
                    }
                }

                if complete {
                    if entry.pending_dismiss {
                        if let Some(cb) = entry.on_dismiss.take() {
                            cb.emit(());
                        }
                        structural_dirty = true;
                        return false;
                    }
                    entry.opacity_transition = None;
                    entry.transition_tick_at = None;
                } else {
                    result.has_active_transitions = true;
                }
            }

            true
        });

        if self.has_active_transitions() {
            result.has_active_transitions = true;
        }

        result.dirty = structural_dirty || transition_dirty;
        result.transition_only = transition_dirty && !structural_dirty;
        if result.dirty {
            self.bump_generation();
        }
        result
    }

    /// Update already-reconciled managed `OverlayRoot` opacity and animation snapshots in place
    /// after a transition-only tick, recording each updated [`OverlayId`].
    pub(crate) fn sync_overlay_root_transitions(
        &self,
        roots: &mut [crate::core::node::OverlayRoot],
        updated_ids: &mut Vec<OverlayId>,
    ) -> bool {
        let managed_count = roots.iter().filter(|r| r.overlay_id.is_some()).count();
        if managed_count != self.entries.len() {
            return false;
        }
        if !self
            .entries
            .iter()
            .all(|entry| roots.iter().any(|root| root.overlay_id == Some(entry.id)))
        {
            return false;
        }
        for root in roots.iter_mut() {
            let Some(id) = root.overlay_id else {
                continue;
            };
            let Some(entry) = self.entries.iter().find(|entry| entry.id == id) else {
                return false;
            };
            let next_opacity = entry.opacity();
            if (root.opacity - next_opacity).abs() > f32::EPSILON
                || entry.opacity_transition.is_some()
            {
                updated_ids.push(id);
            }
            root.opacity = next_opacity;
            root.animation = Some(crate::core::node::OverlayAnimationSource::Snapshot(
                entry.animation.clone(),
                entry.animation_context(),
            ));
        }
        true
    }

    pub(crate) fn trigger_copy_feedback(&mut self, id: OverlayId, duration: Duration) -> bool {
        let now = self.now();
        if duration.is_zero() {
            return false;
        }
        let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == id) else {
            return false;
        };
        if entry.pending_dismiss || entry.copy_text.is_none() {
            return false;
        }
        entry.copy_feedback_until = Some(now + duration);
        self.bump_generation();
        true
    }

    pub(crate) fn set_toast_placement(&mut self, placement: ToastPlacement) {
        self.toast_placement = placement;
    }

    pub(crate) fn set_toast_gap(&mut self, gap: u16) {
        self.toast_gap = gap;
    }

    pub(crate) fn set_toast_margin(&mut self, margin: Padding) {
        self.toast_margin = margin;
    }

    pub(crate) fn toast_config(&self) -> (ToastPlacement, u16, Padding) {
        (self.toast_placement, self.toast_gap, self.toast_margin)
    }

    pub(crate) fn dismiss_toasts(&mut self) {
        if !self.motion.full() {
            let count = self.entries.len();
            self.entries.retain_mut(|entry| {
                if entry.layer != OverlayLayer::Toast {
                    return true;
                }
                if let Some(cb) = entry.on_dismiss.take() {
                    cb.emit(());
                }
                false
            });
            if count != self.entries.len() {
                self.bump_generation();
            }
            return;
        }
        let mut changed = false;
        let now = self.now();
        for entry in &mut self.entries {
            if entry.layer == OverlayLayer::Toast {
                changed |= Self::begin_dismiss(entry, now);
            }
        }
        if changed {
            self.bump_generation();
        }
    }

    pub(crate) fn push_toast(&mut self, toast: Toast) -> OverlayId {
        if self.inline_mode {
            crate::debug::internal_log!("[tui-lipan] inline mode: toast suppressed");
            return self.allocate_id();
        }

        let (placement, gap, margin) = self.toast_config();
        let duration = toast.duration;
        let animation = toast.animation.clone();
        let copy_text = toast.copyable.then(|| {
            toast
                .copy_text
                .clone()
                .unwrap_or_else(|| toast.message.clone())
        });
        let copy_zone_right_padding = if toast.copyable
            && toast.border
            && matches!(toast.copy_affordance, ToastCopyAffordance::BorderGlyph)
        {
            Some(toast.header_padding.right)
        } else {
            None
        };
        let dismiss_policy = if toast.dismiss_on_click {
            DismissPolicy::ClickInside
        } else {
            DismissPolicy::None
        };
        let on_click = toast.on_click.clone();
        let chrome = toast.chrome;
        let restack = toast.restack;
        let content = toast.into_element();
        let content = match restack {
            Some(transition) => restacking(content, transition),
            None => content,
        };
        let entry = OverlayEntry {
            id: OverlayId(0),
            order: 0,
            layer: OverlayLayer::Toast,
            content,
            placement: OverlayPlacement::Stacked {
                placement,
                gap,
                margin,
            },
            dismiss_policy,
            on_dismiss: None,
            on_click,
            created_at: self.now(),
            timeout: Some(Duration::from_secs_f64(duration)),
            captures_focus: false,
            auto_focus: false,
            backdrop: None,
            backdrop_spotlight: Vec::new(),
            chrome,
            captures_pointer: PointerCapture::None,
            animation,
            opacity_transition: None,
            transition_tick_at: None,
            pending_dismiss: false,
            copy_text,
            copy_zone_right_padding,
            copy_feedback_until: None,
            hover_remaining: None,
        };
        self.push(entry)
    }
}

/// Wrap toast content so the overlay root carries a position transition. The overlay reconcile
/// reuses the root by toast id, so a changed stack offset glides from the previous rectangle.
/// `Animated` reports its child's size constraints, so the toast measures as it would unwrapped.
fn restacking(content: Element, transition: crate::animation::TransitionConfig) -> Element {
    crate::widgets::Animated::new(content)
        .position_transition(true)
        .transition(transition)
        .into()
}

pub(crate) fn hovered_toast(
    tree: &crate::core::node::NodeTree,
    x: u16,
    y: u16,
) -> Option<OverlayId> {
    tree.overlay_roots().iter().rev().find_map(|root| {
        (root.layer == OverlayLayer::Toast
            && tree.is_valid(root.id)
            && tree.node(root.id).rect.contains(x as i16, y as i16))
        .then_some(root.overlay_id)
        .flatten()
    })
}

/// Handle for showing toast notifications via `ctx.toast()`.
#[derive(Clone)]
pub struct ToastHandle {
    manager: Rc<RefCell<OverlayManager>>,
}

impl ToastHandle {
    pub(crate) fn new(manager: Rc<RefCell<OverlayManager>>) -> Self {
        Self { manager }
    }

    /// Push a toast and return its ID.
    pub fn push(&self, toast: Toast) -> OverlayId {
        self.manager.borrow_mut().push_toast(toast)
    }

    /// Invoke a live toast's click action from an app shortcut or command.
    /// Honors `dismiss_on_click`. Returns false for a missing, closing or passive toast.
    pub fn activate(&self, id: OverlayId) -> bool {
        let callback = {
            let mut manager = self.manager.borrow_mut();
            let Some(entry) = manager
                .entries()
                .iter()
                .find(|e| e.id == id && e.layer == OverlayLayer::Toast && !e.pending_dismiss)
            else {
                return false;
            };
            let Some(callback) = entry.on_click.clone() else {
                return false;
            };
            if entry.dismiss_policy.dismiss_on_click_inside() {
                manager.dismiss(id);
            }
            callback
        };
        callback.emit(());
        true
    }

    /// Invoke the newest live actionable toast, skipping passive notifications.
    /// Bind this in `Component::on_key` to leave normal focus traversal intact.
    pub fn activate_latest(&self) -> bool {
        let id = self
            .manager
            .borrow()
            .entries()
            .iter()
            .rev()
            .find(|e| e.layer == OverlayLayer::Toast && !e.pending_dismiss && e.on_click.is_some())
            .map(|e| e.id);
        id.is_some_and(|id| self.activate(id))
    }

    /// Dismiss a specific toast by ID.
    pub fn dismiss(&self, id: OverlayId) {
        let _ = self.manager.borrow_mut().dismiss(id);
    }

    /// Dismiss a specific toast synchronously, without its exit transition.
    ///
    /// Use this when replacing an existing toast in place would otherwise leave the fading toast
    /// visible beside its replacement. Returns whether the toast was still on screen, so a
    /// replacement can take over its place without arriving again.
    pub fn dismiss_immediately(&self, id: OverlayId) -> bool {
        self.manager.borrow_mut().dismiss_immediately(id)
    }

    /// Restart a toast's countdown without redrawing it, returning whether it was still alive.
    ///
    /// Use this instead of dismiss-and-push when the replacement toast would render identically:
    /// pushing assigns a fresh order and replays the enter transition, so an unchanged message
    /// visibly blinks and can jump past its neighbors. A renew keeps it exactly where it is.
    ///
    /// `false` means the toast expired or is already fading, so the caller should [`Self::push`]
    /// a new one.
    pub fn renew(&self, id: OverlayId) -> bool {
        self.manager.borrow_mut().renew(id)
    }

    /// Clear all active toasts.
    pub fn clear(&self) {
        self.manager.borrow_mut().dismiss_toasts();
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::thread;

    use super::*;

    struct ToastClickRoot;

    enum ToastClickMsg {
        Show,
        ShowCopy,
        Clicked,
    }

    struct RecordingClipboard(Rc<RefCell<Vec<String>>>);

    impl crate::ClipboardProvider for RecordingClipboard {
        fn read_clipboard_text(&mut self) -> Result<String, crate::ClipboardError> {
            Ok(String::new())
        }

        fn write_clipboard_text(&mut self, text: &str) -> Result<(), crate::ClipboardError> {
            self.0.borrow_mut().push(text.to_string());
            Ok(())
        }
    }

    impl crate::core::component::Component for ToastClickRoot {
        type Message = ToastClickMsg;
        type Properties = ();
        type State = usize;

        fn create_state(&self, _: &()) -> usize {
            0
        }

        fn view(&self, _: &crate::core::component::Context<Self>) -> crate::core::element::Element {
            crate::widgets::Text::new("background").into()
        }

        fn update(
            &mut self,
            msg: ToastClickMsg,
            ctx: &mut crate::core::component::Context<Self>,
        ) -> crate::core::component::Update {
            match msg {
                ToastClickMsg::Show => {
                    ctx.toast().push(
                        Toast::new("saved")
                            .on_click(ctx.link().callback(|_| ToastClickMsg::Clicked)),
                    );
                }
                ToastClickMsg::ShowCopy => {
                    ctx.toast().push(
                        Toast::new("~/short.png")
                            .copy_text("/home/user/short.png")
                            .copy_affordance(ToastCopyAffordance::None)
                            .on_click(ctx.link().callback(|_| ToastClickMsg::Clicked)),
                    );
                }
                ToastClickMsg::Clicked => ctx.state += 1,
            }
            crate::core::component::Update::full()
        }
    }

    #[test]
    fn shortcut_skips_passive_and_closing_toasts_and_releases_the_manager_before_callbacks() {
        let handle = ToastHandle::new(Rc::new(RefCell::new(OverlayManager::new())));
        let calls = Rc::new(RefCell::new(Vec::new()));
        let action = |name| {
            let handle = handle.clone();
            let calls = calls.clone();
            Callback::new(move |_| {
                calls.borrow_mut().push(name);
                handle.push(Toast::new("Updated"));
            })
        };
        let pinned = handle.push(
            Toast::new("Details")
                .dismiss_on_click(false)
                .on_click(action("details")),
        );
        let undo = handle.push(Toast::new("Undo").on_click(action("undo")));
        let info = handle.push(Toast::new("Ready"));
        assert!(!handle.activate(info));
        assert!(handle.activate_latest());
        assert!(!handle.activate(undo));
        assert!(handle.activate_latest());
        assert!(handle.activate(pinned));
        assert_eq!(*calls.borrow(), ["undo", "details", "details"]);
        handle.dismiss_immediately(pinned);
        assert!(!handle.activate_latest());
    }

    #[test]
    fn left_click_runs_toast_action_once_and_dismisses_it() {
        use crate::core::event::{KeyMods, MouseButton, MouseEvent, MouseKind};

        let mut backend = crate::test_backend::TestBackend::new(ToastClickRoot);
        backend.dispatch(ToastClickMsg::Show).unwrap();
        let root = backend.runner.core.tree.overlay_roots()[0].clone();
        let rect = backend.runner.core.tree.node(root.id).rect;
        let click = MouseEvent {
            x: rect.x as u16 + 1,
            y: rect.y as u16 + 1,
            kind: MouseKind::Down(MouseButton::Left),
            mods: KeyMods::NONE,
        };
        assert!(backend.send_mouse(click).unwrap());
        assert_eq!(*backend.state(), 1);
        assert!(backend.send_mouse(click).is_ok());
        assert_eq!(*backend.state(), 1);
    }

    #[test]
    fn right_click_on_action_toast_does_not_activate_it() {
        use crate::core::event::{KeyMods, MouseButton, MouseEvent, MouseKind};

        let mut backend = crate::test_backend::TestBackend::new(ToastClickRoot);
        backend.dispatch(ToastClickMsg::Show).unwrap();
        let root = backend.runner.core.tree.overlay_roots()[0].clone();
        let rect = backend.runner.core.tree.node(root.id).rect;
        assert!(
            backend
                .send_mouse(MouseEvent {
                    x: rect.x as u16 + 1,
                    y: rect.y as u16 + 1,
                    kind: MouseKind::Down(MouseButton::Right),
                    mods: KeyMods::NONE,
                })
                .unwrap()
        );
        assert_eq!(*backend.state(), 0);
    }

    #[test]
    fn right_click_copies_override_instead_of_displayed_message() {
        use crate::core::event::{KeyMods, MouseButton, MouseEvent, MouseKind};

        let written = Rc::new(RefCell::new(Vec::new()));
        let app = crate::app::context::App::new()
            .clipboard_provider(RecordingClipboard(Rc::clone(&written)));
        let mut backend = crate::test_backend::TestBackend::new_with_app(app, ToastClickRoot, ());
        backend.dispatch(ToastClickMsg::ShowCopy).unwrap();
        let root = backend.runner.core.tree.overlay_roots()[0].clone();
        let rect = backend.runner.core.tree.node(root.id).rect;
        assert!(
            backend
                .send_mouse(MouseEvent {
                    x: rect.x as u16 + 1,
                    y: rect.y as u16 + 1,
                    kind: MouseKind::Down(MouseButton::Right),
                    mods: KeyMods::NONE,
                })
                .unwrap()
        );
        assert_eq!(written.borrow().as_slice(), ["/home/user/short.png"]);
        assert_eq!(*backend.state(), 0);
    }

    #[test]
    fn toast_copy_feedback_marks_entry_active() {
        let mut manager = OverlayManager::new();
        let id = manager.push_toast(Toast::new("copy me").copyable(true));

        assert!(manager.trigger_copy_feedback(id, Duration::from_millis(150)));
        assert!(manager.entries[0].copy_feedback_active());
    }

    #[test]
    fn toast_copy_feedback_tick_clears_expired_flash() {
        let mut manager = OverlayManager::new();
        let id = manager.push_toast(Toast::new("copy me").copyable(true));

        assert!(manager.trigger_copy_feedback(id, Duration::from_millis(1)));
        thread::sleep(Duration::from_millis(5));
        let tick = manager.tick_at(Instant::now());

        assert!(tick.dirty);
        assert!(!manager.entries[0].copy_feedback_active());
        assert!(manager.entries[0].copy_feedback_until.is_none());
    }

    #[test]
    fn renew_extends_the_countdown_without_disturbing_the_render() {
        let mut manager = OverlayManager::new();
        let id = manager.push_toast(Toast::new("message").duration(10.0));
        settle_entry_transition(&mut manager.entries[0]);
        let order = manager.entries[0].order;
        let generation = manager.generation();
        let created_at = manager.entries[0].created_at;

        thread::sleep(Duration::from_millis(5));
        assert!(manager.renew(id));

        assert!(manager.entries[0].created_at > created_at);
        // Everything the renderer reads must be untouched, and the cached overlay snapshot must
        // stay valid - a renew that bumped the generation would force a pointless re-clone.
        assert_eq!(manager.entries[0].order, order);
        assert_eq!(manager.generation(), generation);
        assert!(manager.entries[0].opacity_transition.is_none());
    }

    #[test]
    fn renew_keeps_a_toast_alive_past_its_original_timeout() {
        let timeout = Duration::from_millis(10);
        let mut manager = OverlayManager::new();
        let id = manager.push_toast(Toast::new("held").duration(timeout.as_secs_f64()));
        let created_at = manager.entries[0].created_at;

        // `sleep` guarantees only a lower bound, so the renewal lands at least
        // 5ms after creation and may overshoot by any amount.
        thread::sleep(Duration::from_millis(5));
        assert!(manager.renew(id));
        let renewed_at = manager.entries[0].created_at;

        // Drive the clock from the observed renewal instant instead of sleeping
        // toward the deadline: this tick is inside the renewed window by
        // construction, and clears the original deadline because renewing moved
        // `created_at` forward by at least the sleep above. Sleeping 7ms against
        // a 10ms timeout instead left a 3ms margin that a loaded runner could
        // overshoot, which failed in CI.
        let tick = renewed_at + timeout - Duration::from_millis(1);
        assert!(
            tick > created_at + timeout,
            "the tick must clear the original deadline"
        );
        manager.tick_at(tick);

        assert!(
            !manager.entries[0].pending_dismiss,
            "the renewed deadline has not passed yet"
        );
    }

    #[test]
    fn renew_reports_failure_for_a_toast_that_cannot_be_extended() {
        let mut manager = OverlayManager::new();
        let missing = manager.push_toast(Toast::new("gone"));
        assert!(manager.dismiss_immediately(missing));
        assert!(
            !manager.renew(missing),
            "an expired toast cannot be renewed"
        );

        let fading = manager.push_toast(Toast::new("fading"));
        assert!(manager.dismiss(fading));
        assert!(
            !manager.renew(fading),
            "a toast mid-exit cannot be pulled back"
        );
    }

    #[test]
    fn renew_does_not_reorder_a_toast_among_its_neighbors() {
        let mut manager = OverlayManager::new();
        let first = manager.push_toast(Toast::new("first"));
        let second = manager.push_toast(Toast::new("second"));

        assert!(manager.renew(first));

        let ids: Vec<_> = manager.entries.iter().map(|entry| entry.id).collect();
        assert_eq!(ids, vec![first, second]);
    }

    #[test]
    fn hovering_pauses_and_then_resumes_the_remaining_timeout() {
        let mut manager = OverlayManager::new();
        let id = manager.push_toast(Toast::new("held").duration(3.0));
        settle_entry_transition(&mut manager.entries[0]);
        age_entry_timeout(&mut manager.entries[0], Duration::from_millis(2_500));

        assert!(!manager.set_hovered_toast(Some(id)));
        let remaining = manager.entries[0]
            .hover_remaining
            .expect("hover should capture the remaining timeout");
        assert!(remaining <= Duration::from_millis(500));

        age_entry_timeout(&mut manager.entries[0], Duration::from_secs(10));
        manager.tick_at(Instant::now());
        assert!(!manager.entries[0].pending_dismiss);

        assert!(!manager.set_hovered_toast(None));
        age_entry_timeout(
            &mut manager.entries[0],
            remaining + Duration::from_millis(1),
        );
        manager.tick_at(Instant::now());
        assert!(manager.entries[0].pending_dismiss);
    }

    #[test]
    fn hovering_during_exit_revives_toast_with_post_hover_grace() {
        let mut manager = OverlayManager::new();
        let id = manager.push_toast(Toast::new("caught").duration(3.0));
        settle_entry_transition(&mut manager.entries[0]);
        age_entry_timeout(&mut manager.entries[0], Duration::from_secs(3));
        manager.tick_at(Instant::now());
        age_entry_transition(&mut manager.entries[0], Duration::from_millis(50));
        manager.tick_at(Instant::now());
        let faded_opacity = manager.entries[0].opacity();

        assert!(manager.set_hovered_toast(Some(id)));
        assert!(!manager.entries[0].pending_dismiss);
        assert_eq!(
            manager.entries[0].hover_remaining,
            Some(Duration::from_secs(1))
        );
        assert_eq!(manager.entries[0].opacity(), faded_opacity);

        assert!(!manager.set_hovered_toast(None));
        age_entry_timeout(&mut manager.entries[0], Duration::from_millis(999));
        manager.tick_at(Instant::now());
        assert!(!manager.entries[0].pending_dismiss);
        age_entry_timeout(&mut manager.entries[0], Duration::from_millis(2));
        manager.tick_at(Instant::now());
        assert!(manager.entries[0].pending_dismiss);
    }

    #[test]
    fn motion_preference_delivers_one_callback_per_dismissal() {
        for motion in [
            crate::MotionPreference::Reduced,
            crate::MotionPreference::Off,
        ] {
            let mut manager = OverlayManager::new();
            manager.motion = motion;
            let dismissed = Rc::new(RefCell::new(Vec::new()));
            let first = manager.push_toast(Toast::new("one").duration(1.0));
            let second = manager.push_toast(Toast::new("two").duration(2.0));
            let third = manager.push_toast(Toast::new("three").duration(3.0));
            for entry in &mut manager.entries {
                let dismissed = dismissed.clone();
                let id = entry.id;
                entry.on_dismiss = Some(Callback::new(move |()| dismissed.borrow_mut().push(id)));
            }
            manager.set_hovered_toast(Some(first));
            assert!(manager.dismiss(second));
            assert!(!manager.dismiss(second));
            assert!(manager.tick_at(manager.next_expiration().unwrap()).dirty);
            assert!(manager.next_expiration().is_none());
            manager.dismiss_toasts();
            manager.dismiss_toasts();
            assert!(manager.entries().is_empty());
            assert_eq!(dismissed.borrow().as_slice(), [second, third, first]);
        }
    }

    #[test]
    fn immediate_dismiss_removes_toast_without_an_exit_transition() {
        let mut manager = OverlayManager::new();
        let first = manager.push_toast(Toast::new("first"));
        let second = manager.push_toast(Toast::new("second"));

        assert!(manager.dismiss_immediately(first));
        assert_eq!(manager.entries.len(), 1);
        assert_eq!(manager.entries[0].id, second);
        assert!(!manager.entries[0].pending_dismiss);
    }

    #[test]
    fn normal_dismiss_fades_from_the_current_opacity_before_removal() {
        let mut manager = OverlayManager::new();
        let id = manager.push_toast(Toast::new("message"));
        settle_entry_transition(&mut manager.entries[0]);

        assert!(manager.dismiss(id));
        let entry = &manager.entries[0];
        assert!(entry.pending_dismiss);
        assert_eq!(entry.opacity(), 1.0);

        age_entry_transition(&mut manager.entries[0], Duration::from_millis(50));
        manager.tick_at(Instant::now());
        assert_eq!(manager.entries.len(), 1);
        assert!(manager.entries[0].opacity() > 0.0);
        assert!(manager.entries[0].opacity() < 1.0);

        age_entry_transition(&mut manager.entries[0], Duration::from_millis(100));
        manager.tick_at(Instant::now());
        assert!(manager.entries.is_empty());
    }

    #[test]
    fn timeout_starts_exit_transition_without_consuming_it_in_the_same_tick() {
        let mut manager = OverlayManager::new();
        manager.push_toast(Toast::new("message").duration(0.0));
        settle_entry_transition(&mut manager.entries[0]);

        manager.tick_at(Instant::now());

        assert_eq!(manager.entries.len(), 1);
        assert!(manager.entries[0].pending_dismiss);
        assert_eq!(manager.entries[0].opacity(), 1.0);
    }

    fn settle_entry_transition(entry: &mut OverlayEntry) {
        entry.opacity_transition = None;
        entry.transition_tick_at = None;
    }

    fn age_entry_transition(entry: &mut OverlayEntry, age: Duration) {
        let now = Instant::now();
        entry.transition_tick_at = Some(now.checked_sub(age).unwrap_or(now));
    }

    fn age_entry_timeout(entry: &mut OverlayEntry, age: Duration) {
        entry.created_at = entry
            .created_at
            .checked_sub(age)
            .unwrap_or(entry.created_at);
    }
}
