//! Property-scoped transition registry.
//!
//! Components call [`crate::core::component::Context::transition`] to obtain an
//! interpolated value for a single style slot (color, scalar, ...). The
//! registry stores per-key transition state across frames, ticks active
//! transitions every animation frame, and drops entries that were not read
//! during a frame.
//!
//! A transition is either *view-resolved* or *render-resolved*. `transition()` hands the current
//! value to `view()`, which may have used it for anything, so advancing it needs a `view()` pass.
//! `animated_color()`, `animated_amount()`, and `pulsing_amount()` hand out a late-bound value
//! instead - a [`Paint::Animated`] or an [`EffectAmount`] carrying an [`AnimationHandle`] - which
//! the renderer resolves while painting. The value never escapes into `view()`, so advancing it is
//! a repaint.
//!
//! A repaint of what, though? While a draw resolves a late-bound value, the renderer says which
//! screen area it is painting ([`paint_area_scope`]), and the registry records that area against
//! the entry. When the entry later changes, those areas are all the screen that can show it, so
//! the runtime repaints just them ([`TransitionTick::render_damage`]) rather than the whole frame.
//! A value resolved with no area in scope could be anywhere, and its change asks for a full paint.

use std::any::{Any, TypeId};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::time::Duration;

use crate::animation::AnimationHandle;
use crate::animation::transition::{Lerp, Transition, TransitionConfig};
use crate::callback::ScopeId;
use crate::core::element::Key;
use crate::style::{Color, EffectAmount, EffectPulse, Paint, Rect};

/// The identity of a registry entry: the component instance that asked for it, and its key.
///
/// Scoped like every other piece of component-local keyed state, so two instances of one component
/// using the same literal key animate independently.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct AnimationKey {
    pub(crate) scope: ScopeId,
    pub(crate) key: Key,
}

impl AnimationKey {
    pub(crate) fn new(scope: ScopeId, key: impl Into<Key>) -> Self {
        Self {
            scope,
            key: key.into(),
        }
    }
}

/// How much of the screen a draw paints, which decides what it proves about who reads a slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PaintExtent {
    /// The whole tree is painted, so a slot nothing resolved has no consumer on screen.
    Full,
    /// Only part of it - a few damaged terminal rows - so an unresolved slot proves nothing.
    Partial,
}

trait DynEntry: Any {
    fn entry_type_id(&self) -> TypeId;
    /// Advance by `dt` of capped animation time, with `now` the uncapped runtime clock.
    fn tick(&mut self, dt: Duration, now: Duration) -> bool;
    /// Bring a pulse's sample up to `now` at once, as it becomes visible again.
    fn wake(&mut self, now: Duration);
    fn is_animating(&self) -> bool;
    /// Whether this entry animates until it is dropped, rather than settling.
    fn is_perpetual(&self) -> bool;
    fn state(&self) -> &EntryState;
    fn state_mut(&mut self) -> &mut EntryState;
    fn as_any_mut(&mut self) -> &mut dyn Any;
    fn as_any(&self) -> &dyn Any;
}

/// Bookkeeping every entry carries, whatever its value type.
struct EntryState {
    /// The view epoch of the entry's scope when the entry was last requested. See
    /// [`AnimationRegistry::note_view`].
    requested_epoch: Cell<u64>,
    /// Set when the value is handed out late-bound - as a handle the renderer resolves - rather
    /// than as a concrete value. The view then cannot have baked the value into anything but a
    /// render input, which is what makes advancing it a repaint instead of a rebuild.
    render_resolved: Cell<bool>,
    render_interval: Cell<Option<Duration>>,
    /// Paint epoch in which a renderer last read this entry. See
    /// [`AnimationRegistry::begin_paint`].
    resolved_epoch: u64,
    /// Only valid for resolved_epoch. Keep the allocation across full paints.
    read_area: Option<ReadArea>,
    /// A perpetual animation the latest full paint did not read: it neither advances nor asks for
    /// paints until a paint reads it again.
    suspended: Cell<bool>,
}

impl EntryState {
    // A full paint starts a fresh set of areas. Partial paints extend that set.
    fn record_read(&mut self, epoch: u64) {
        let read = self
            .read_area
            .get_or_insert_with(|| ReadArea::Areas(Vec::new()));
        if self.resolved_epoch != epoch {
            match read {
                ReadArea::Areas(areas) => areas.clear(),
                ReadArea::Unbounded => *read = ReadArea::Areas(Vec::new()),
            }
            self.resolved_epoch = epoch;
        }
        read.record(current_paint_area());
    }

    fn new(
        render_resolved: bool,
        render_interval: Option<Duration>,
        paint_epoch: u64,
        requested_epoch: u64,
    ) -> Self {
        Self {
            requested_epoch: Cell::new(requested_epoch),
            render_resolved: Cell::new(render_resolved),
            render_interval: Cell::new(render_interval),
            resolved_epoch: paint_epoch,
            read_area: None,
            suspended: Cell::new(false),
        }
    }
}

struct TypedEntry<T: Lerp + PartialEq + 'static> {
    current: T,
    target: T,
    animation: Option<RenderAnimation<T>>,
    state: EntryState,
}

/// Explicit controls are distinct from ordinary sticky-target requests.
enum TransitionRequest<T> {
    Target(T),
    Restart { from: Option<T>, target: T },
    Snap(T),
}

impl<T> TransitionRequest<T> {
    fn target(&self) -> &T {
        match self {
            Self::Target(target) | Self::Snap(target) | Self::Restart { target, .. } => target,
        }
    }
}

impl<T: Lerp + PartialEq + 'static> TypedEntry<T> {
    fn request_transition(&mut self, request: TransitionRequest<T>, config: TransitionConfig) {
        let target = request.target().clone();
        // A pulsing key asked for a target instead settles from wherever the pulse is. A finite
        // transition always runs to its end, so it is never suspended.
        let was_pulsing = matches!(self.animation, Some(RenderAnimation::Pulse(_)));
        self.state.suspended.set(false);
        if let TransitionRequest::Snap(value) = request {
            self.current = value.clone();
            self.target = value;
            self.animation = None;
            return;
        }
        let restart = matches!(request, TransitionRequest::Restart { .. });
        if let TransitionRequest::Restart {
            from: Some(from), ..
        } = request
        {
            self.current = from;
        }
        if self.target != target || was_pulsing || restart {
            let from = self.current.clone();
            self.target = target.clone();
            if config.duration.is_zero() {
                self.current = target.clone();
                self.animation = None;
            } else {
                self.animation = Some(RenderAnimation::Transition(Transition::new(
                    from,
                    target.clone(),
                    config.duration,
                    config.easing,
                )));
            }
        }
    }
}

/// What moves an entry's value between frames.
enum RenderAnimation<T: Lerp> {
    /// Toward the entry's target, then done.
    Transition(Transition<T>),
    /// Back and forth forever, sampled on the pulse's own timeline.
    Pulse(PulseState<T>),
}

/// A running pulse: its shape, and how far along its own timeline it is.
struct PulseState<T> {
    from: T,
    to: T,
    period: Duration,
    easing: crate::animation::Easing,
    /// Time between samples. The value only changes on a sample, so every paint between two of
    /// them - a partial terminal-damage repaint included - sees the same value.
    interval: Duration,
    /// Runtime clock reading the pulse started at. The timeline is measured against the real
    /// clock, not summed from capped animation steps, so a stalled loop never slows the pulse.
    started: Duration,
    /// Time since the pulse started, as of its latest sample.
    elapsed: Duration,
}

impl<T: Lerp> PulseState<T> {
    /// The value at the latest sample point at or before `elapsed`.
    fn sample(&self) -> T {
        let interval = self.interval.as_nanos().max(1);
        let sampled = self.elapsed.as_nanos() / interval * interval;
        let period = self.period.as_nanos().max(1);
        let t = (sampled % period) as f64 / period as f64;
        // Triangle wave: 0 at the start of the cycle, 1 halfway, back to 0 at the end.
        let rise = (1.0 - (2.0 * t - 1.0).abs()) as f32;
        T::lerp(&self.from, &self.to, self.easing.apply(rise))
    }
}

impl<T: Lerp + PartialEq + 'static> DynEntry for TypedEntry<T> {
    fn entry_type_id(&self) -> TypeId {
        TypeId::of::<T>()
    }

    fn tick(&mut self, dt: Duration, now: Duration) -> bool {
        let new_current = match self.animation.as_mut() {
            None => return false,
            Some(RenderAnimation::Transition(transition)) => {
                transition.tick(dt);
                if transition.is_complete() {
                    let settled = self.target.clone();
                    self.animation = None;
                    settled
                } else {
                    transition.current()
                }
            }
            Some(RenderAnimation::Pulse(pulse)) => {
                pulse.elapsed = now.saturating_sub(pulse.started);
                pulse.sample()
            }
        };
        let changed = new_current != self.current;
        self.current = new_current;
        changed
    }

    fn wake(&mut self, now: Duration) {
        if let Some(RenderAnimation::Pulse(pulse)) = self.animation.as_mut() {
            pulse.elapsed = now.saturating_sub(pulse.started);
            self.current = pulse.sample();
        }
    }

    fn is_animating(&self) -> bool {
        self.animation.is_some()
    }

    fn is_perpetual(&self) -> bool {
        matches!(self.animation, Some(RenderAnimation::Pulse(_)))
    }

    fn state(&self) -> &EntryState {
        &self.state
    }

    fn state_mut(&mut self) -> &mut EntryState {
        &mut self.state
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// What the current draw resolves late-bound values against.
struct RenderScope {
    registry: std::rc::Rc<AnimationRegistry>,
    /// The runtime clock when the draw began. Custom effects read it as
    /// [`EffectContext::elapsed`](crate::style::EffectContext::elapsed); registry animations only
    /// read it to catch a suspended pulse up as it becomes visible again. Otherwise they change
    /// only when the registry ticks.
    elapsed: Duration,
}

thread_local! {
    /// The registry and clock the current draw resolves late-bound values against.
    ///
    /// Ambient rather than threaded through every renderer for the same reason the render-time
    /// terminal background is: a late-bound paint or amount can surface anywhere in any widget,
    /// and the alternative is a parameter on every style conversion in the backend.
    static RENDER_SCOPE: RefCell<Option<RenderScope>> = const { RefCell::new(None) };
}

/// The screen a renderer is painting: one rectangle, or a few disjoint ones when a node also
/// paints on chrome that belongs to an ancestor, such as an integrated scrollbar on a frame's
/// border. Small and `Copy`, since the render walk opens one around every node.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct PaintArea {
    rects: [Rect; PaintArea::MAX],
    len: u8,
}

impl PaintArea {
    const MAX: usize = 3;

    pub(crate) fn new(rect: Rect) -> Self {
        Self::default().with(rect)
    }

    /// This area and `rect`. Past the few rectangles it holds, `rect` is folded into the last one,
    /// which then bounds both: larger, never smaller than the cells it must cover.
    pub(crate) fn with(mut self, rect: Rect) -> Self {
        if rect.is_empty() {
            return self;
        }
        let len = usize::from(self.len);
        if len < Self::MAX {
            self.rects[len] = rect;
            self.len += 1;
        } else {
            self.rects[len - 1] = self.rects[len - 1].bounding(&rect);
        }
        self
    }

    pub(crate) fn rects(&self) -> &[Rect] {
        &self.rects[..usize::from(self.len)]
    }
}

thread_local! {
    /// The screen areas the renderer is painting right now, innermost last. A late-bound value
    /// resolved while this is non-empty is recorded against the top area; resolved while it is
    /// empty, it could be painting anywhere. See [`paint_area_scope`].
    static PAINT_AREAS: RefCell<Vec<PaintArea>> = const { RefCell::new(Vec::new()) };
}

/// RAII guard ending a [`paint_area_scope`].
pub(crate) struct PaintAreaScope(());

impl Drop for PaintAreaScope {
    fn drop(&mut self) {
        PAINT_AREAS.with(|areas| {
            areas.borrow_mut().pop();
        });
    }
}

/// Declare that everything painted until the guard drops lands inside `area`, in frame cells.
///
/// The render walk opens one around each node it paints, covering everything that node draws,
/// including chrome it paints on an ancestor. A renderer that knows a value only reaches part of
/// its node can open a narrower one around that part. The area must cover *every* cell a value
/// resolved inside it can colour: it is what gets repainted when the value changes, and a cell
/// left outside keeps its stale colour.
pub(crate) fn paint_area_scope(area: PaintArea) -> PaintAreaScope {
    PAINT_AREAS.with(|areas| areas.borrow_mut().push(area));
    PaintAreaScope(())
}

/// The area the renderer is painting, or `None` when no scope says.
fn current_paint_area() -> Option<PaintArea> {
    PAINT_AREAS.with(|areas| areas.borrow().last().copied())
}

/// RAII guard restoring the previously installed render scope on drop.
///
/// Dropping it also ends the draw: if it was a full paint, perpetual animations it did not read
/// are suspended. See [`AnimationRegistry::begin_paint`].
pub(crate) struct RenderRegistryScope {
    previous: Option<RenderScope>,
    previous_areas: Option<Vec<PaintArea>>,
}

impl Drop for RenderRegistryScope {
    fn drop(&mut self) {
        let ending = RENDER_SCOPE
            .with(|slot| std::mem::replace(&mut *slot.borrow_mut(), self.previous.take()));
        if let Some(areas) = self.previous_areas.take() {
            PAINT_AREAS.replace(areas);
        }
        if let Some(scope) = ending {
            scope.registry.finish_paint();
        }
    }
}

/// Make `registry` the one this draw resolves late-bound values against, and `elapsed` the
/// runtime clock reading it paints at, until the guard drops.
///
/// A [`PaintExtent::Full`] draw starts a new paint epoch: see [`AnimationRegistry::begin_paint`].
pub(crate) fn set_render_registry(
    registry: std::rc::Rc<AnimationRegistry>,
    elapsed: Duration,
    extent: PaintExtent,
) -> RenderRegistryScope {
    if extent == PaintExtent::Full {
        registry.begin_paint();
    }
    let elapsed = if registry.motion.full() {
        elapsed
    } else {
        Duration::ZERO
    };
    let prev =
        RENDER_SCOPE.with(|slot| slot.borrow_mut().replace(RenderScope { registry, elapsed }));
    RenderRegistryScope {
        previous_areas: prev.as_ref().map(|_| PAINT_AREAS.take()),
        previous: prev,
    }
}

/// The colour a late-bound paint currently holds, if a registry is installed and still has it.
pub(crate) fn resolve_render_paint(handle: AnimationHandle) -> Option<Color> {
    resolve_render_handle(handle)
}

/// The amount a late-bound scalar currently holds, if a registry is installed and still has it.
pub(crate) fn resolve_render_scalar(handle: AnimationHandle) -> Option<f32> {
    resolve_render_handle(handle)
}

pub(crate) fn render_pulse_range(handle: AnimationHandle) -> Option<(f32, f32)> {
    RENDER_SCOPE.with(|installed| installed.borrow().as_ref()?.registry.pulse_range(handle))
}

fn resolve_render_handle<T: Lerp + PartialEq + Copy + 'static>(
    handle: AnimationHandle,
) -> Option<T> {
    RENDER_SCOPE.with(|installed| {
        installed
            .borrow()
            .as_ref()
            .and_then(|scope| scope.registry.resolve::<T>(handle, scope.elapsed))
    })
}

pub(crate) fn render_motion() -> crate::MotionPreference {
    RENDER_SCOPE.with(|installed| {
        installed
            .borrow()
            .as_ref()
            .map(|s| s.registry.motion)
            .unwrap_or_default()
    })
}

/// The decorative clock, frozen at zero outside a draw or with continuous motion disabled.
pub(crate) fn render_elapsed() -> Duration {
    RENDER_SCOPE.with(|installed| {
        installed
            .borrow()
            .as_ref()
            .map_or(Duration::ZERO, |scope| scope.elapsed)
    })
}

/// One entry of the handle table: who holds the slot now, and its current generation.
struct RenderSlot {
    key: Option<AnimationKey>,
    generation: u16,
}

/// Registry of per-key property transitions.
///
/// Owned by [`crate::core::runtime_env::RuntimeEnv`] and shared across all
/// component contexts in a runtime.
#[derive(Default)]
pub(crate) struct AnimationRegistry {
    pub(crate) motion: crate::MotionPreference,
    entries: RefCell<HashMap<AnimationKey, Box<dyn DynEntry>>>,
    /// The handle table. [`Paint`] and [`EffectAmount`] must stay small and `Copy`, so they name
    /// their entry by an [`AnimationHandle`] - slot plus generation - rather than holding the key.
    /// One table serves every value type: a key holds one type for its whole life, and resolving a
    /// handle as the wrong type finds nothing.
    ///
    /// A slot is released when its entry is dropped and reused with the next generation, so the
    /// table is bounded by the animations alive at once, not by every key a long session has
    /// ever used.
    render_slots: RefCell<Vec<RenderSlot>>,
    free_slots: RefCell<Vec<u16>>,
    handle_by_key: RefCell<HashMap<AnimationKey, AnimationHandle>>,
    generation: Cell<u64>,
    /// Counts full paints. A perpetual animation whose slot no full paint resolved has nothing on
    /// screen reading it - a hover effect nobody hovers, a scope scrolled away - and is suspended
    /// until one does, rather than repainting an idle app forever.
    paint_epoch: Cell<u64>,
    /// Whether a full paint has begun and not yet finished.
    painting: Cell<bool>,
    /// Whether recorded paint areas still describe the screen: set by a full paint,
    /// cleared by a draw that moved painted content without recording where it went.
    read_areas_valid: Cell<bool>,
    /// Scopes whose `view()` ran since the last [`end_frame_gc`](Self::end_frame_gc).
    viewed_scopes: RefCell<std::collections::HashSet<ScopeId>>,
    /// Per-scope view epoch, bumped each time a scope's `view()` begins. An entry owned by a
    /// viewed scope survives collection only if the scope's latest view requested it.
    scope_epochs: RefCell<HashMap<ScopeId, u64>>,
}

/// What advancing the registry by one frame requires of the runtime.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct TransitionTick {
    /// A value some `view()` read as a concrete value changed, so the view must run again for it to
    /// reach the screen.
    pub(crate) view_changed: bool,
    /// A late-bound value changed. The renderer resolves those itself, so a repaint is enough.
    pub(crate) render_changed: bool,
    /// How much of the screen the late-bound values that changed can reach.
    pub(crate) render_damage: RenderDamage,
}

/// The screen a set of changed late-bound values can reach.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum RenderDamage {
    /// Nowhere: nothing on screen reads the values that changed.
    #[default]
    None,
    /// These areas, in frame cells, and nowhere else.
    Areas(Vec<Rect>),
    /// Somewhere no area accounts for: a value was resolved outside every paint area, or the
    /// recorded areas no longer describe the screen. Only a full paint is safe.
    Unbounded,
}

impl RenderDamage {
    fn add(&mut self, read: Option<&ReadArea>) {
        match (read, &mut *self) {
            (_, Self::Unbounded) | (None, _) => {}
            (Some(ReadArea::Unbounded), _) => *self = Self::Unbounded,
            (Some(ReadArea::Areas(areas)), Self::None) => *self = Self::Areas(areas.clone()),
            (Some(ReadArea::Areas(areas)), Self::Areas(all)) => {
                for area in areas {
                    if !all.contains(area) {
                        all.push(*area);
                    }
                }
            }
        }
    }
}

/// Where an entry's value was painted since the latest full paint.
#[derive(Clone, Debug, PartialEq, Eq)]
enum ReadArea {
    Areas(Vec<Rect>),
    /// Somewhere no paint area accounts for.
    Unbounded,
}

/// Distinct areas kept per entry before they are folded into one that bounds them all. A value read
/// by a long list is still correct as one area; it just repaints the rows between.
const MAX_READ_AREAS: usize = 32;

impl ReadArea {
    fn record(&mut self, area: Option<PaintArea>) {
        let Some(area) = area else {
            *self = Self::Unbounded;
            return;
        };
        for rect in area.rects() {
            self.record_rect(*rect);
        }
    }

    fn record_rect(&mut self, area: Rect) {
        let Self::Areas(areas) = self else {
            return;
        };
        if area.is_empty() || areas.iter().any(|known| known.contains_rect(&area)) {
            return;
        }
        areas.retain(|known| !area.contains_rect(known));
        areas.push(area);
        if areas.len() > MAX_READ_AREAS {
            let bounds = areas
                .iter()
                .copied()
                .reduce(|a, b| a.bounding(&b))
                .expect("more than the limit");
            *areas = vec![bounds];
        }
    }
}

/// Whether `entry` is a render-resolved animation that should keep asking for paints.
fn is_live_render_animation(entry: &dyn DynEntry) -> bool {
    let state = entry.state();
    entry.is_animating() && state.render_resolved.get() && !state.suspended.get()
}

impl AnimationRegistry {
    pub(crate) fn new(motion: crate::MotionPreference) -> Self {
        Self {
            motion,
            ..Self::default()
        }
    }

    /// Read or update the transition entry keyed by `key`, returning the current
    /// interpolated value.
    ///
    /// Behavior:
    /// - First call for a key: stores `target` as the resting value, returns `target` unchanged.
    /// - Subsequent calls with the same `target`: returns the entry's current value
    ///   (interpolated by tick).
    /// - Subsequent calls with a different `target`: starts a transition from the
    ///   current value to the new target using `config`.
    /// - Zero-duration transitions snap immediately.
    ///
    /// # Panics
    /// Panics if `key` was previously used with a different value type — the
    /// registry stores a fixed type per key.
    pub(crate) fn transition<T: Lerp + PartialEq + 'static>(
        &self,
        key: AnimationKey,
        target: T,
        config: TransitionConfig,
    ) -> T {
        self.advance(key, TransitionRequest::Target(target), config, false, None)
    }

    pub(crate) fn restart_transition<T: Lerp + PartialEq + 'static>(
        &self,
        key: AnimationKey,
        from: Option<T>,
        target: T,
        config: TransitionConfig,
    ) {
        self.advance(
            key,
            TransitionRequest::Restart { from, target },
            config,
            true,
            None,
        );
    }

    pub(crate) fn snap_transition<T: Lerp + PartialEq + 'static>(
        &self,
        key: AnimationKey,
        value: T,
    ) {
        self.advance(
            key,
            TransitionRequest::Snap(value),
            TransitionConfig::default(),
            true,
            None,
        );
    }

    /// Like [`transition`](Self::transition), but hands back a [`Paint`] that names the entry instead
    /// of its current colour.
    ///
    /// The renderer resolves the handle while painting, so the element tree holds still for the
    /// whole fade and the runtime can answer each frame with a repaint. Because the caller never
    /// sees the interpolated colour, it cannot have used it for anything but a style — which is
    /// exactly the property that makes skipping `view()` sound.
    pub(crate) fn animated_paint(
        &self,
        key: AnimationKey,
        target: Color,
        config: TransitionConfig,
        frame_interval: Option<Duration>,
    ) -> Paint {
        let current = self.advance(
            key.clone(),
            TransitionRequest::Target(target),
            config,
            true,
            frame_interval,
        );
        match self.handle_or_forget(key) {
            Some(handle) => Paint::Animated {
                handle,
                fallback: current,
            },
            None => Paint::Solid(current),
        }
    }

    /// Like [`animated_paint`](Self::animated_paint), for the strength of a render-time color
    /// transform: an [`EffectAmount`] naming the entry instead of its current value.
    pub(crate) fn animated_amount(
        &self,
        key: AnimationKey,
        target: f32,
        config: TransitionConfig,
        frame_interval: Option<Duration>,
    ) -> EffectAmount {
        let current = self.advance(
            key.clone(),
            TransitionRequest::Target(target),
            config,
            true,
            frame_interval,
        );
        match self.handle_or_forget(key) {
            Some(handle) => EffectAmount::animated(handle, target),
            None => EffectAmount::fixed(current),
        }
    }

    /// Like [`animated_amount`](Self::animated_amount), for an amount that pulses instead of
    /// settling. The registry owns the pulse's timeline and samples it at the pulse's frame rate.
    pub(crate) fn pulsing_amount(
        &self,
        key: AnimationKey,
        pulse: EffectPulse,
        now: Duration,
    ) -> EffectAmount {
        if !self.motion.full() {
            return EffectAmount::fixed(pulse.from);
        }
        let current = self.advance_pulse(key.clone(), pulse, now);
        match self.handle_or_forget(key) {
            Some(handle) => EffectAmount::pulsing(handle, pulse.from),
            None => EffectAmount::fixed(current),
        }
    }

    /// The handle naming `key`, minting one on first use - or, when every slot is taken, drop the
    /// entry just advanced and return [`None`].
    ///
    /// The caller then hands out a plain value. Dropping the entry keeps that honest: an entry no
    /// handle names could only keep animating - and scheduling paints - for nothing on screen. The
    /// animation degrades to a static value until a slot frees up, rather than misbinding.
    fn handle_or_forget(&self, key: AnimationKey) -> Option<AnimationHandle> {
        let handle = self.handle_for(key.clone());
        if handle.is_none() {
            self.entries.borrow_mut().remove(&key);
        }
        handle
    }

    /// The handle naming `key`, minting one on first use from a released slot if there is one.
    fn handle_for(&self, key: AnimationKey) -> Option<AnimationHandle> {
        if let Some(handle) = self.handle_by_key.borrow().get(&key) {
            return Some(*handle);
        }
        let mut slots = self.render_slots.borrow_mut();
        let slot = match self.free_slots.borrow_mut().pop() {
            Some(slot) => slot,
            None => {
                let slot = u16::try_from(slots.len()).ok()?;
                slots.push(RenderSlot {
                    key: None,
                    generation: 0,
                });
                slot
            }
        };
        let entry = &mut slots[usize::from(slot)];
        entry.key = Some(key.clone());
        let handle = AnimationHandle::new(slot, entry.generation);
        self.handle_by_key.borrow_mut().insert(key, handle);
        Some(handle)
    }

    /// Give `key`'s slot back, bumping its generation so no handle minted for `key` resolves again.
    ///
    /// A slot whose generations are spent is retired rather than wrapped, so a stale handle can
    /// never come to name a later occupant.
    fn release_handle(&self, key: &AnimationKey) {
        let Some(handle) = self.handle_by_key.borrow_mut().remove(key) else {
            return;
        };
        let mut slots = self.render_slots.borrow_mut();
        let slot = &mut slots[usize::from(handle.slot())];
        slot.key = None;
        if let Some(next) = AnimationHandle::next_generation(slot.generation) {
            slot.generation = next;
            self.free_slots.borrow_mut().push(handle.slot());
        }
    }

    /// The current value behind a late-bound handle, or [`None`] if it no longer resolves or names
    /// another type.
    ///
    /// Stamps the entry as read in this paint. A suspended pulse read here is visible again: it
    /// is caught up to its latest sample at `now` before its value is returned, so the paint that
    /// wakes it shows where the pulse is rather than where it was when it was hidden. A pulse that
    /// is already running returns its stored sample, whatever `now` says.
    fn resolve<T: Lerp + PartialEq + Copy + 'static>(
        &self,
        handle: AnimationHandle,
        now: Duration,
    ) -> Option<T> {
        let slots = self.render_slots.borrow();
        let slot = slots.get(usize::from(handle.slot()))?;
        if slot.generation != handle.generation() {
            return None;
        }
        let key = slot.key.as_ref()?;
        let mut entries = self.entries.borrow_mut();
        let entry = entries.get_mut(key)?;
        if entry.state().suspended.replace(false) {
            entry.wake(now);
        }
        entry.state_mut().record_read(self.paint_epoch.get());
        let typed = entry.as_any().downcast_ref::<TypedEntry<T>>()?;
        Some(typed.current)
    }

    /// The `(from, to)` endpoints of a live pulsing scalar handle, without mutating read tracking.
    fn pulse_range(&self, handle: AnimationHandle) -> Option<(f32, f32)> {
        let slots = self.render_slots.borrow();
        let slot = slots.get(usize::from(handle.slot()))?;
        if slot.generation != handle.generation() {
            return None;
        }
        let key = slot.key.as_ref()?;
        let entries = self.entries.borrow();
        let entry = entries.get(key)?;
        let typed = entry.as_any().downcast_ref::<TypedEntry<f32>>()?;
        match typed.animation.as_ref() {
            Some(RenderAnimation::Pulse(pulse)) => Some((pulse.from, pulse.to)),
            _ => None,
        }
    }

    /// The current colour behind a late-bound paint, or [`None`] if the handle no longer resolves.
    #[cfg(test)]
    pub(crate) fn resolve_paint(&self, handle: AnimationHandle) -> Option<Color> {
        self.resolve(handle, Duration::ZERO)
    }

    /// The current amount behind a late-bound scalar, or [`None`] if the handle no longer
    /// resolves.
    #[cfg(test)]
    pub(crate) fn resolve_scalar(&self, handle: AnimationHandle) -> Option<f32> {
        self.resolve(handle, Duration::ZERO)
    }

    fn advance<T: Lerp + PartialEq + 'static>(
        &self,
        key: AnimationKey,
        request: TransitionRequest<T>,
        config: TransitionConfig,
        render_resolved: bool,
        render_interval: Option<Duration>,
    ) -> T {
        let target = request.target().clone();
        let requested_epoch = self.view_epoch(key.scope);
        let mut entries = self.entries.borrow_mut();
        let entry = entries.entry(key).or_insert_with(|| {
            Box::new(TypedEntry::<T> {
                current: target.clone(),
                target: target.clone(),
                animation: None,
                state: EntryState::new(
                    render_resolved,
                    render_interval,
                    self.paint_epoch.get(),
                    requested_epoch,
                ),
            })
        });

        if entry.entry_type_id() != TypeId::of::<T>() {
            panic!(
                "Ctx::transition called with a different value type for the same key (existing type id mismatch)"
            );
        }

        let typed: &mut TypedEntry<T> = entry
            .as_any_mut()
            .downcast_mut()
            .expect("type id checked above");

        typed.state.requested_epoch.set(requested_epoch);
        // A key read as a concrete value even once must keep asking for view passes: some view has
        // baked that value into something the renderer cannot re-derive.
        if !render_resolved {
            typed.state.render_resolved.set(false);
        }
        if matches!(request, TransitionRequest::Target(_)) {
            typed.state.render_interval.set(render_interval);
        }

        if !matches!(request, TransitionRequest::Target(_)) && !typed.state.render_resolved.get() {
            self.generation.set(self.generation.get().wrapping_add(1));
        }
        // An arbitrary scalar may control position or size. Only colors are known to be safe.
        let config = if std::any::TypeId::of::<T>() == std::any::TypeId::of::<Color>() {
            self.motion.fade(config)
        } else if self.motion.full() {
            config
        } else {
            TransitionConfig {
                duration: Duration::ZERO,
                ..config
            }
        };
        typed.request_transition(request, config);

        typed.current.clone()
    }

    /// Read or start the pulse keyed by `key`, returning its current sample.
    ///
    /// A new key starts at `pulse.from`. A key that keeps the same shape keeps its timeline; a new
    /// shape keeps the timeline too and resamples, so changing a pulse's amplitude does not restart
    /// its phase. A key that was transitioning starts pulsing from the beginning of the cycle.
    fn advance_pulse(&self, key: AnimationKey, pulse: EffectPulse, now: Duration) -> f32 {
        let interval = pulse.interval();
        let requested_epoch = self.view_epoch(key.scope);
        let mut entries = self.entries.borrow_mut();
        let entry = entries.entry(key).or_insert_with(|| {
            Box::new(TypedEntry::<f32> {
                current: pulse.from,
                target: pulse.from,
                animation: None,
                state: EntryState::new(
                    true,
                    Some(interval),
                    self.paint_epoch.get(),
                    requested_epoch,
                ),
            })
        });

        if entry.entry_type_id() != TypeId::of::<f32>() {
            panic!(
                "Ctx::transition called with a different value type for the same key (existing type id mismatch)"
            );
        }

        let typed: &mut TypedEntry<f32> = entry
            .as_any_mut()
            .downcast_mut()
            .expect("type id checked above");
        typed.state.requested_epoch.set(requested_epoch);
        typed.state.render_interval.set(Some(interval));

        let (started, elapsed) = match &typed.animation {
            // A running pulse keeps its last sample until the next one, unless it was given a new
            // start: then its timeline moves there at once.
            Some(RenderAnimation::Pulse(running))
                if pulse.start.is_none_or(|start| start == running.started) =>
            {
                (running.started, running.elapsed)
            }
            Some(RenderAnimation::Pulse(_)) => {
                let started = pulse.start.unwrap_or(now);
                (started, now.saturating_sub(started))
            }
            // A pulse that is (re)starting has a consumer in mind: count it as live until a full
            // paint says otherwise. An explicit start before now joins the timeline part way; one
            // after it holds at `from` until then.
            _ => {
                typed.state.suspended.set(false);
                let started = pulse.start.unwrap_or(now);
                (started, now.saturating_sub(started))
            }
        };
        let state = PulseState {
            from: pulse.from,
            to: pulse.to,
            period: pulse.period,
            easing: pulse.easing,
            interval,
            started,
            elapsed,
        };
        typed.current = state.sample();
        typed.target = pulse.from;
        typed.animation = Some(RenderAnimation::Pulse(state));
        typed.current
    }

    /// Advance all in-flight transitions by `dt`, reporting what the change requires.
    ///
    /// Values a view read concretely need that view to run again; late-bound values only need the
    /// screen redrawn. The memo generation is bumped only for the former, so a fade does not
    /// invalidate memoized subtrees that never depended on it.
    ///
    /// `dt` is the capped animation step, which keeps a finite transition from skipping to its end
    /// after a stall. `now` is the uncapped runtime clock: a pulse samples its timeline against it,
    /// so a stalled loop never slows a pulse down. A suspended pulse is not advanced at all.
    pub(crate) fn tick(&self, dt: Duration, now: Duration) -> TransitionTick {
        let mut entries = self.entries.borrow_mut();
        let epoch = self.paint_epoch.get();
        let read_areas_valid = self.read_areas_valid.get();
        let mut result = TransitionTick::default();
        for entry in entries.values_mut() {
            if entry.state().suspended.get() {
                continue;
            }
            if entry.tick(dt, now) {
                if entry.state().render_resolved.get() {
                    result.render_changed = true;
                    // An entry no paint has read since the latest full one has nothing on screen.
                    if read_areas_valid {
                        let state = entry.state();
                        if state.resolved_epoch == epoch {
                            result.render_damage.add(state.read_area.as_ref());
                        }
                    } else {
                        result.render_damage = RenderDamage::Unbounded;
                    }
                } else {
                    result.view_changed = true;
                }
            }
        }
        if result.view_changed {
            self.generation
                .set(self.generation.get().wrapping_add(1).max(1));
        }
        result
    }

    /// Begin a new ownership snapshot for `scope`: its `view()` is about to run.
    ///
    /// Bumps the scope's view epoch, so only keys requested from here on count as owned by the
    /// latest view - a view that runs twice before a collection (two scoped refreshes, a retry)
    /// owns what its last run asked for, not the union of both runs.
    pub(crate) fn note_view(&self, scope: ScopeId) {
        *self.scope_epochs.borrow_mut().entry(scope).or_insert(0) += 1;
        self.viewed_scopes.borrow_mut().insert(scope);
    }

    /// The current view epoch of `scope`: how many times its `view()` has begun.
    fn view_epoch(&self, scope: ScopeId) -> u64 {
        self.scope_epochs.borrow().get(&scope).copied().unwrap_or(0)
    }

    /// Drop the entries no mounted view still owns. Called after a successful component render or
    /// scoped refresh; full renders call it after sweeping the component tree, while a scoped
    /// refresh does not sweep, so a descendant it stopped rendering still counts as mounted until
    /// the next full render.
    ///
    /// Ownership is per scope, because not every scope's `view()` runs every frame:
    ///
    /// - a scope that is no longer mounted (`is_mounted` says no) loses all its entries;
    /// - a scope whose `view()` ran since the last collection keeps exactly the keys its latest
    ///   run requested;
    /// - a scope that is mounted but did not run - a memoized component whose cached subtree was
    ///   reused, or one a scoped refresh skipped - keeps everything. Its cached elements still hold
    ///   the handles, so its animations must keep running behind them.
    ///
    /// A dropped entry's handle slot is released for reuse under a new generation. Handles still
    /// held by an old element tree then fail to resolve and fall back to their own resting value,
    /// rather than naming whatever animation takes the slot next.
    pub(crate) fn end_frame_gc(&self, is_mounted: impl Fn(ScopeId) -> bool) {
        let viewed = std::mem::take(&mut *self.viewed_scopes.borrow_mut());
        let mut dropped = Vec::new();
        {
            let epochs = self.scope_epochs.borrow();
            let mut entries = self.entries.borrow_mut();
            entries.retain(|key, entry| {
                let requested_by_latest_view =
                    || Some(entry.state().requested_epoch.get()) == epochs.get(&key.scope).copied();
                let keep = is_mounted(key.scope)
                    && (!viewed.contains(&key.scope) || requested_by_latest_view());
                if !keep {
                    dropped.push(key.clone());
                }
                keep
            });
        }
        self.scope_epochs
            .borrow_mut()
            .retain(|&scope, _| is_mounted(scope));
        for key in &dropped {
            self.release_handle(key);
        }
        if !dropped.is_empty() {
            self.generation
                .set(self.generation.get().wrapping_add(1).max(1));
        }
    }

    /// Whether any transition or pulse is still moving.
    #[cfg(test)]
    pub(crate) fn has_active(&self) -> bool {
        self.entries.borrow().values().any(|e| e.is_animating())
    }

    /// Start a full paint: a new paint epoch that every entry the paint resolves is stamped with.
    /// When the paint ends ([`finish_paint`](Self::finish_paint)), a perpetual render animation
    /// stamped with an older epoch had no reader on screen and is suspended.
    ///
    /// It also starts recording afresh where each entry is painted: the whole tree paints, so every
    /// area that shows an entry is recorded again, at wherever layout has put it now.
    pub(crate) fn begin_paint(&self) {
        self.paint_epoch.set(self.paint_epoch.get().wrapping_add(1));
        self.painting.set(true);
        self.read_areas_valid.set(true);
    }

    /// Forget where entries were painted, until the next full paint records it again.
    ///
    /// For a draw that moves painted content without repainting it, such as an incremental scroll
    /// shifting rows on the host: the recorded areas then name cells the values have left.
    pub(crate) fn invalidate_read_areas(&self) {
        self.read_areas_valid.set(false);
    }

    /// End the current draw. After a full paint, suspend the perpetual render animations it did
    /// not read. A partial paint proves nothing about who reads what, so it changes nothing.
    pub(crate) fn finish_paint(&self) {
        if !self.painting.replace(false) {
            return;
        }
        let epoch = self.paint_epoch.get();
        for entry in self.entries.borrow().values() {
            let state = entry.state();
            if entry.is_perpetual() && state.render_resolved.get() && state.resolved_epoch != epoch
            {
                state.suspended.set(true);
            }
        }
    }

    /// Whether an active transition has a concrete value baked into view output.
    pub(crate) fn has_active_view_transition(&self) -> bool {
        self.entries
            .borrow()
            .values()
            .any(|entry| entry.is_animating() && !entry.state().render_resolved.get())
    }

    /// Whether an active transition is resolved by the renderer from a late-bound value.
    #[cfg(test)]
    pub(crate) fn has_active_render_transition(&self) -> bool {
        self.entries
            .borrow()
            .values()
            .any(|entry| is_live_render_animation(entry.as_ref()))
    }

    /// Fastest cadence requested by an active render-resolved transition, falling back to the app
    /// default.
    pub(crate) fn active_render_transition_interval(&self, default: Duration) -> Option<Duration> {
        self.entries
            .borrow()
            .values()
            .filter(|entry| is_live_render_animation(entry.as_ref()))
            .map(|entry| entry.state().render_interval.get().unwrap_or(default))
            .min()
    }

    /// Generation counter for memo invalidation. Bumped whenever an active
    /// transition advances or an entry is dropped.
    pub(crate) fn generation(&self) -> u64 {
        self.generation.get()
    }

    /// The current value of the scalar entry `key`, if it exists.
    #[cfg(test)]
    pub(crate) fn current_scalar(&self, key: &AnimationKey) -> Option<f32> {
        let entries = self.entries.borrow();
        let typed = entries
            .get(key)?
            .as_any()
            .downcast_ref::<TypedEntry<f32>>()?;
        Some(typed.current)
    }

    #[cfg(test)]
    pub(crate) fn entry_count(&self) -> usize {
        self.entries.borrow().len()
    }

    /// Slots in the handle table, taken or free.
    #[cfg(test)]
    pub(crate) fn slot_count(&self) -> usize {
        self.render_slots.borrow().len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::animation::easing::Easing;
    use crate::style::Color;

    /// The registry handle a late-bound amount names.
    fn amount_slot(amount: EffectAmount) -> AnimationHandle {
        amount.handle().expect("a late-bound amount names a handle")
    }

    impl From<&'static str> for AnimationKey {
        fn from(key: &'static str) -> Self {
            AnimationKey::new(ScopeId(0), key)
        }
    }

    /// End a frame for the single-scope unit tests, and begin scope 0's next view: whatever the
    /// test requests after this is what that view owns at the next `gc`.
    fn gc(reg: &AnimationRegistry) {
        reg.end_frame_gc(|_| true);
        reg.note_view(ScopeId(0));
    }

    fn cfg(ms: u64) -> TransitionConfig {
        TransitionConfig {
            duration: Duration::from_millis(ms),
            easing: Easing::Linear,
        }
    }

    #[test]
    fn first_call_returns_target_with_no_transition() {
        let reg = AnimationRegistry::default();
        let v = reg.transition::<Color>("k".into(), Color::Red, cfg(100));
        assert_eq!(v, Color::Red);
        assert!(!reg.has_active());
    }

    #[test]
    fn changing_target_starts_transition_and_ticks_toward_it() {
        let reg = AnimationRegistry::default();
        // Frame 1: anchor at red.
        let v0 = reg.transition::<Color>("k".into(), Color::Red, cfg(100));
        assert_eq!(v0, Color::Red);

        // Frame 2: target becomes blue. Should return current (red) and start a transition.
        let v1 = reg.transition::<Color>("k".into(), Color::Blue, cfg(100));
        assert_eq!(v1, Color::Red);
        assert!(reg.has_active());

        // Tick halfway. Value should change.
        let changed = reg.tick(Duration::from_millis(50), Duration::ZERO);
        assert!(changed.view_changed);

        // Read again with same target — should return the interpolated current,
        // not red and not blue.
        let v2 = reg.transition::<Color>("k".into(), Color::Blue, cfg(100));
        assert!(v2 != Color::Red && v2 != Color::Blue);

        // Tick to completion.
        let _ = reg.tick(Duration::from_millis(60), Duration::ZERO);
        assert!(!reg.has_active());
        let v3 = reg.transition::<Color>("k".into(), Color::Blue, cfg(100));
        assert_eq!(v3, Color::Blue);
    }

    #[test]
    fn zero_duration_snaps_immediately() {
        let reg = AnimationRegistry::default();
        let _ = reg.transition::<Color>("k".into(), Color::Red, cfg(0));
        let v = reg.transition::<Color>("k".into(), Color::Blue, cfg(0));
        // First call after target change still returns previous current, but the
        // transition completes the moment we tick.
        // For zero-duration, our implementation snaps `current = target` immediately:
        assert_eq!(v, Color::Blue);
        assert!(!reg.has_active());
    }

    #[test]
    fn end_frame_gc_drops_untouched_keys() {
        let reg = AnimationRegistry::default();
        let _ = reg.transition::<Color>("a".into(), Color::Red, cfg(100));
        let _ = reg.transition::<Color>("b".into(), Color::Red, cfg(100));
        assert_eq!(reg.entry_count(), 2);
        gc(&reg);
        // After GC, since end_frame_gc resets touched flags, the next gc would
        // drop everything. But within a frame both were touched, so both remain.
        assert_eq!(reg.entry_count(), 2);

        // Simulate a frame where only "a" was read.
        let _ = reg.transition::<Color>("a".into(), Color::Red, cfg(100));
        gc(&reg);
        assert_eq!(reg.entry_count(), 1);
    }

    #[test]
    fn tick_with_no_active_returns_false() {
        let reg = AnimationRegistry::default();
        let _ = reg.transition::<Color>("k".into(), Color::Red, cfg(100));
        assert_eq!(
            reg.tick(Duration::from_millis(16), Duration::ZERO),
            TransitionTick::default()
        );
    }

    #[test]
    fn f32_transitions_supported() {
        let reg = AnimationRegistry::default();
        let _ = reg.transition::<f32>("scalar".into(), 0.0, cfg(100));
        let _ = reg.transition::<f32>("scalar".into(), 1.0, cfg(100));
        let _ = reg.tick(Duration::from_millis(50), Duration::ZERO);
        let v = reg.transition::<f32>("scalar".into(), 1.0, cfg(100));
        assert!((0.4..=0.6).contains(&v));
    }

    #[test]
    fn active_transitions_report_whether_they_need_view_or_paint() {
        let reg = AnimationRegistry::default();
        let _ = reg.transition::<f32>("layout".into(), 0.0, cfg(100));
        let _ = reg.animated_paint("chrome".into(), Color::Red, cfg(100), None);
        assert!(!reg.has_active_view_transition());
        assert!(!reg.has_active_render_transition());

        let _ = reg.transition::<f32>("layout".into(), 1.0, cfg(100));
        let _ = reg.animated_paint("chrome".into(), Color::Blue, cfg(100), None);
        assert!(reg.has_active_view_transition());
        assert!(reg.has_active_render_transition());
    }

    #[test]
    fn animated_amounts_advance_as_render_changes_and_resolve_by_slot() {
        let reg = AnimationRegistry::default();
        let _ = reg.animated_amount("tint".into(), 0.0, cfg(100), None);
        let amount = reg.animated_amount("tint".into(), 0.2, cfg(100), None);
        assert!(
            amount.is_transition(),
            "expected a late-bound amount, got {amount:?}"
        );
        assert_eq!(amount.resting_value(), 0.2, "it rests at its target");
        let slot = amount_slot(amount);
        assert!(reg.has_active_render_transition());
        assert!(!reg.has_active_view_transition());

        let tick = reg.tick(Duration::from_millis(50), Duration::ZERO);
        assert!(tick.render_changed);
        assert!(
            !tick.view_changed,
            "a late-bound amount never needs a view pass"
        );
        let midway = reg.resolve_scalar(slot).expect("slot resolves");
        assert!((0.09..=0.11).contains(&midway), "{midway}");

        // The same key read again hands out an identical value for the whole transition.
        let again = reg.animated_amount("tint".into(), 0.2, cfg(100), None);
        assert_eq!(again, amount);
    }

    #[test]
    fn colour_and_scalar_slots_share_one_id_space_without_crosstalk() {
        let reg = AnimationRegistry::default();
        let paint = reg.animated_paint("chrome".into(), Color::Red, cfg(100), None);
        let amount = reg.animated_amount("tint".into(), 0.5, cfg(100), None);
        let Paint::Animated {
            handle: paint_slot, ..
        } = paint
        else {
            panic!("expected an animated paint");
        };
        let amount_slot = amount_slot(amount);
        assert_ne!(paint_slot, amount_slot);
        assert_eq!(reg.resolve_paint(paint_slot), Some(Color::Red));
        assert_eq!(reg.resolve_scalar(amount_slot), Some(0.5));
        assert_eq!(reg.resolve_scalar(paint_slot), None);
        assert_eq!(reg.resolve_paint(amount_slot), None);
    }

    #[test]
    fn a_scalar_read_concretely_keeps_asking_for_view_passes() {
        let reg = AnimationRegistry::default();
        let _ = reg.animated_amount("shared".into(), 0.0, cfg(100), None);
        let _ = reg.transition::<f32>("shared".into(), 0.0, cfg(100));
        let _ = reg.animated_amount("shared".into(), 1.0, cfg(100), None);
        let tick = reg.tick(Duration::from_millis(50), Duration::ZERO);
        assert!(
            tick.view_changed,
            "some view baked the concrete value in, so it must run again"
        );
    }

    #[test]
    fn render_scope_resolves_slots_and_the_draw_clock() {
        let reg = std::rc::Rc::new(AnimationRegistry::default());
        let _ = reg.animated_amount("tint".into(), 0.0, cfg(100), None);
        let amount = reg.animated_amount("tint".into(), 1.0, cfg(100), None);
        let _ = reg.tick(Duration::from_millis(25), Duration::ZERO);
        assert_eq!(amount.resolved(), 1.0, "outside a draw the target answers");
        assert_eq!(render_elapsed(), Duration::ZERO);
        {
            let _scope = set_render_registry(
                std::rc::Rc::clone(&reg),
                Duration::from_secs(3),
                PaintExtent::Full,
            );
            assert!((amount.resolved() - 0.25).abs() < 1e-4);
            assert_eq!(render_elapsed(), Duration::from_secs(3));
        }
        assert_eq!(render_elapsed(), Duration::ZERO);
    }

    fn pulse(frame_rate: u16) -> EffectPulse {
        EffectPulse::new(0.0, 1.0)
            .period(Duration::from_millis(1000))
            .easing(crate::animation::Easing::Linear)
            .frame_rate(frame_rate)
    }

    fn ms(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    #[test]
    fn a_pulse_starts_at_from_and_moves_only_when_ticked() {
        let reg = AnimationRegistry::default();
        let amount = reg.pulsing_amount("breath".into(), pulse(10), ms(5_000));
        assert!(amount.is_pulse());
        let slot = amount_slot(amount);
        assert_eq!(reg.resolve_scalar(slot), Some(0.0), "it starts at from");
        assert!(reg.has_active_render_transition());
        assert!(!reg.has_active_view_transition());
        assert_eq!(
            reg.active_render_transition_interval(ms(33)),
            Some(ms(100)),
            "it asks for its own cadence"
        );

        let tick = reg.tick(ms(100), ms(5_100));
        assert!(tick.render_changed && !tick.view_changed);
        assert!((reg.resolve_scalar(slot).unwrap() - 0.2).abs() < 1e-6);
        assert_eq!(
            reg.pulsing_amount("breath".into(), pulse(10), ms(5_100)),
            amount,
            "the tree holds one amount for the whole pulse"
        );
        assert!(
            (reg.resolve_scalar(slot).unwrap() - 0.2).abs() < 1e-6,
            "re-reading the key keeps the pulse's timeline"
        );
    }

    /// A pulse's timeline is the runtime clock, not the capped step the ticker hands transitions.
    #[test]
    fn a_stalled_tick_samples_the_pulse_at_the_real_elapsed_time() {
        let reg = AnimationRegistry::default();
        let slot = amount_slot(reg.pulsing_amount("breath".into(), pulse(10), ms(0)));
        // A 350 ms stall arrives as one capped 100 ms step.
        let _ = reg.tick(ms(100), ms(350));
        assert!(
            (reg.resolve_scalar(slot).unwrap() - 0.6).abs() < 1e-6,
            "sampled at 300 ms, the latest sample point the real clock has passed"
        );
    }

    /// A pulse given a start is a function of the clock alone: it holds at `from` until its start,
    /// and one first asked for late joins its timeline where the clock says instead of starting
    /// over.
    #[test]
    fn a_pulse_with_a_start_follows_the_clock_from_there() {
        let reg = AnimationRegistry::default();
        let anchored = pulse(10).starting_at(ms(1_000));

        let early = amount_slot(reg.pulsing_amount("early".into(), anchored, ms(400)));
        assert_eq!(
            reg.resolve_scalar(early),
            Some(0.0),
            "held at from before its start"
        );
        let _ = reg.tick(ms(100), ms(900));
        assert_eq!(reg.resolve_scalar(early), Some(0.0), "still holding");
        let _ = reg.tick(ms(100), ms(1_300));
        assert!(
            (reg.resolve_scalar(early).unwrap() - 0.6).abs() < 1e-6,
            "300 ms into its timeline"
        );

        let late = amount_slot(reg.pulsing_amount("late".into(), anchored, ms(1_300)));
        assert!(
            (reg.resolve_scalar(late).unwrap() - 0.6).abs() < 1e-6,
            "asked for late, it joins the same point of the same timeline"
        );

        let moved = amount_slot(reg.pulsing_amount(
            "early".into(),
            pulse(10).starting_at(ms(1_200)),
            ms(1_300),
        ));
        assert_eq!(moved, early);
        assert!(
            (reg.resolve_scalar(early).unwrap() - 0.2).abs() < 1e-6,
            "a moved start moves the running timeline with it"
        );
    }

    /// Two pulses ticked on the fastest shared cadence each change value only at their own rate.
    #[test]
    fn each_pulse_keeps_its_own_sampling_cadence() {
        let reg = AnimationRegistry::default();
        let slow = amount_slot(reg.pulsing_amount("slow".into(), pulse(10), ms(0)));
        let fast = amount_slot(reg.pulsing_amount("fast".into(), pulse(30), ms(0)));
        let shared = reg
            .active_render_transition_interval(ms(33))
            .expect("pulses are active");
        assert_eq!(shared, crate::app::context::frame_interval(30));

        let (mut slow_changes, mut fast_changes) = (0, 0);
        let (mut slow_prev, mut fast_prev) = (0.0, 0.0);
        let mut now = Duration::ZERO;
        // Half a period, so the linear rise never turns around onto an equal value.
        for _ in 0..15 {
            now += shared;
            let _ = reg.tick(shared, now);
            let (s, f) = (
                reg.resolve_scalar(slow).unwrap(),
                reg.resolve_scalar(fast).unwrap(),
            );
            slow_changes += usize::from(s != slow_prev);
            fast_changes += usize::from(f != fast_prev);
            (slow_prev, fast_prev) = (s, f);
        }
        assert_eq!(
            fast_changes, 15,
            "the 30 fps pulse moves on every shared frame"
        );
        assert!(
            (4..=5).contains(&slow_changes),
            "the 10 fps pulse moves about every third frame: {slow_changes}"
        );
    }

    #[test]
    fn a_pulse_handed_a_target_settles_from_where_it_is() {
        let reg = AnimationRegistry::default();
        let _ = reg.pulsing_amount("alert".into(), pulse(30), ms(0));
        let _ = reg.tick(ms(50), ms(300));
        let settling = reg.animated_amount("alert".into(), 0.0, cfg(100), None);
        let slot = amount_slot(settling);
        let from = reg.resolve_scalar(slot).unwrap();
        assert!(from > 0.5, "the fade starts mid-breath: {from}");
        let _ = reg.tick(ms(50), ms(350));
        let midway = reg.resolve_scalar(slot).unwrap();
        assert!(midway < from && midway > 0.0, "{midway}");
        let _ = reg.tick(ms(60), ms(410));
        assert_eq!(reg.resolve_scalar(slot), Some(0.0));
        assert!(!reg.has_active(), "and then the key is at rest");
    }

    #[test]
    fn a_pulse_nobody_reads_is_collected() {
        let reg = AnimationRegistry::default();
        let _ = reg.pulsing_amount("alert".into(), pulse(10), ms(0));
        gc(&reg);
        gc(&reg);
        assert_eq!(reg.entry_count(), 0);
        assert!(
            reg.active_render_transition_interval(ms(33)).is_none(),
            "so it stops asking for paints"
        );
    }

    /// A pulse that a full paint did not read has no consumer on screen, so it stops asking for
    /// paints until a paint reads it again. A partial paint proves nothing either way.
    #[test]
    fn a_pulse_no_full_paint_reads_is_suspended_until_one_does() {
        let reg = std::rc::Rc::new(AnimationRegistry::default());
        let slot = amount_slot(reg.pulsing_amount("hover".into(), pulse(10), ms(0)));
        assert!(
            reg.has_active_render_transition(),
            "live until proven unread"
        );

        {
            let _paint = set_render_registry(std::rc::Rc::clone(&reg), ms(0), PaintExtent::Full);
        }
        assert!(
            !reg.has_active_render_transition(),
            "the full paint never read it"
        );
        assert_eq!(reg.active_render_transition_interval(ms(33)), None);
        assert_eq!(
            reg.tick(ms(100), ms(100)),
            TransitionTick::default(),
            "a suspended pulse does not advance or ask for a paint"
        );

        {
            let _paint = set_render_registry(std::rc::Rc::clone(&reg), ms(150), PaintExtent::Full);
            let _ = EffectAmount::pulsing(slot, 0.0).resolved();
        }
        assert!(
            reg.has_active_render_transition(),
            "a paint that reads it wakes it"
        );
        let _ = reg.tick(ms(100), ms(250));
        assert!(
            (reg.resolve_scalar(slot).unwrap() - 0.4).abs() < 1e-6,
            "on its unbroken timeline"
        );

        {
            let _damage =
                set_render_registry(std::rc::Rc::clone(&reg), ms(260), PaintExtent::Partial);
        }
        assert!(
            reg.has_active_render_transition(),
            "a partial repaint that skipped its rows does not suspend it"
        );
    }

    #[test]
    fn a_finite_transition_runs_to_its_end_without_a_reader() {
        let reg = std::rc::Rc::new(AnimationRegistry::default());
        let _ = reg.animated_amount("fade".into(), 0.0, cfg(100), None);
        let _ = reg.animated_amount("fade".into(), 1.0, cfg(100), None);
        {
            let _paint = set_render_registry(std::rc::Rc::clone(&reg), ms(0), PaintExtent::Full);
        }
        assert!(reg.has_active_render_transition());
        assert!(reg.tick(ms(50), ms(50)).render_changed);
    }

    /// Two instances of one component using the same literal key must not share an entry.
    #[test]
    fn the_same_key_in_two_scopes_names_two_animations() {
        let reg = AnimationRegistry::default();
        let a = AnimationKey::new(ScopeId(1), "alert");
        let b = AnimationKey::new(ScopeId(2), "alert");
        let a_amount = reg.pulsing_amount(a.clone(), pulse(10), ms(0));
        let _ = reg.tick(ms(100), ms(700));
        let b_amount = reg.pulsing_amount(b.clone(), pulse(10), ms(700));
        assert_ne!(amount_slot(a_amount), amount_slot(b_amount));
        assert_eq!(
            reg.resolve_scalar(amount_slot(b_amount)),
            Some(0.0),
            "B starts at from"
        );
        assert!(reg.resolve_scalar(amount_slot(a_amount)).unwrap() > 0.5);

        let _ = reg.animated_amount(a, 0.0, cfg(100), None);
        let _ = reg.tick(ms(100), ms(800));
        assert!(
            (reg.resolve_scalar(amount_slot(b_amount)).unwrap() - 0.2).abs() < 1e-6,
            "settling A leaves B pulsing on its own timeline"
        );
    }

    /// Scoped keys make every mounted instance a new key. Slots must be recycled as instances go,
    /// or a long session would exhaust the handle table one pane at a time.
    #[test]
    fn handle_slots_are_recycled_as_animations_are_dropped() {
        let reg = AnimationRegistry::default();
        // More instances over the session's life than a u16 could ever name at once.
        for scope in 0..70_000u32 {
            let key = AnimationKey::new(ScopeId(scope), "pane-alert-tint");
            let amount = reg.pulsing_amount(key, pulse(10), ms(0));
            assert!(
                amount.is_pulse(),
                "instance {scope} still gets a live pulse"
            );
            // The instance unmounts.
            reg.end_frame_gc(|_| false);
        }
        assert_eq!(
            reg.slot_count(),
            5,
            "each slot serves 2^14 instances in turn before it retires"
        );
        assert_eq!(reg.entry_count(), 0);
    }

    /// A handle left in an old tree must not resolve to whatever animation reuses its slot.
    #[test]
    fn a_stale_handle_never_resolves_to_the_slots_next_occupant() {
        let reg = AnimationRegistry::default();
        let old = amount_slot(reg.animated_amount("old".into(), 0.25, cfg(100), None));
        gc(&reg);
        gc(&reg);
        let new = amount_slot(reg.animated_amount("new".into(), 0.75, cfg(100), None));
        assert_eq!(new.slot(), old.slot(), "the slot was reused");
        assert_ne!(new, old, "under a new generation");
        assert_eq!(reg.resolve_scalar(new), Some(0.75));
        assert_eq!(
            reg.resolve_scalar(old),
            None,
            "the old handle falls back to its own resting value"
        );
    }

    /// With every slot taken by a live animation, a new one gets a plain value - and no entry, so
    /// it cannot schedule paints nothing on screen could show.
    #[test]
    fn an_exhausted_handle_table_hands_out_plain_values_without_animating() {
        let reg = AnimationRegistry::default();
        for scope in 0..=u32::from(u16::MAX) {
            let key = AnimationKey::new(ScopeId(scope), "held");
            let _ = reg.animated_amount(key, 0.0, cfg(100), None);
        }
        assert_eq!(reg.slot_count(), usize::from(u16::MAX) + 1);
        let overflow = AnimationKey::new(ScopeId(u32::MAX), "overflow");
        let amount = reg.pulsing_amount(overflow.clone(), pulse(10), ms(0));
        assert_eq!(
            amount,
            EffectAmount::fixed(0.0),
            "the pulse's resting value"
        );
        assert!(
            !reg.entries.borrow().contains_key(&overflow),
            "and no entry left animating for nothing"
        );
        assert_eq!(reg.active_render_transition_interval(ms(33)), None);
    }

    /// A suspended pulse becomes visible on its latest sample, not on the one it was hidden at.
    /// A pulse that never stopped being read keeps its stored sample whatever the draw clock says.
    #[test]
    fn a_waking_pulse_catches_up_but_a_running_one_keeps_its_sample() {
        let reg = std::rc::Rc::new(AnimationRegistry::default());
        let hidden = amount_slot(reg.pulsing_amount("hidden".into(), pulse(10), ms(0)));
        let shown = amount_slot(reg.pulsing_amount("shown".into(), pulse(10), ms(0)));
        let _ = reg.tick(ms(100), ms(200));
        let paint = |now, read_hidden: bool| {
            let _paint = set_render_registry(std::rc::Rc::clone(&reg), now, PaintExtent::Full);
            let shown = EffectAmount::pulsing(shown, 0.0).resolved();
            let hidden = read_hidden.then(|| EffectAmount::pulsing(hidden, 0.0).resolved());
            (shown, hidden)
        };

        // Only `shown` is read: `hidden` is suspended at its 200 ms sample.
        let (shown_value, _) = paint(ms(250), false);
        assert!((shown_value - 0.4).abs() < 1e-6);

        // 550 ms later, with no tick in between, a full paint reads both.
        let (shown_value, hidden_value) = paint(ms(750), true);
        assert!(
            (hidden_value.unwrap() - 0.6).abs() < 1e-6,
            "the waking paint shows the 700 ms sample (0.6 on a linear 0-1-0 rise), not 0.4"
        );
        assert!(
            (shown_value - 0.4).abs() < 1e-6,
            "a running pulse only moves on ticks, so paints between them agree"
        );
    }

    /// A slot retires when its generations are spent, so a handle kept from its first use never
    /// comes to name a later occupant - however many times the slot turned over.
    #[test]
    fn a_first_generation_handle_never_aliases_a_later_occupant() {
        let reg = AnimationRegistry::default();
        let first = amount_slot(reg.animated_amount(
            AnimationKey::new(ScopeId(0), "first"),
            0.5,
            cfg(100),
            None,
        ));
        reg.end_frame_gc(|_| false);
        for scope in 1..=(1u32 << AnimationHandle::GENERATION_BITS) + 1 {
            let key = AnimationKey::new(ScopeId(scope), "churn");
            let handle = amount_slot(reg.animated_amount(key, 0.25, cfg(100), None));
            assert_ne!(handle, first, "instance {scope} got the first handle back");
            assert_eq!(
                reg.resolve_scalar(first),
                None,
                "the first handle resolved to instance {scope}"
            );
            reg.end_frame_gc(|_| false);
        }
        assert_eq!(reg.slot_count(), 2, "slot 0 retired; slot 1 took over");
    }

    /// GC is per scope: a scope whose view ran keeps what it read, a mounted scope whose view did
    /// not run (a memo hit) keeps everything, and an unmounted scope keeps nothing.
    #[test]
    fn gc_drops_only_what_a_mounted_view_stopped_asking_for() {
        let reg = AnimationRegistry::default();
        let viewed = ScopeId(2);
        let retained = ScopeId(3);
        let gone = ScopeId(4);
        let request = |scope, key| {
            let _ = reg.pulsing_amount(AnimationKey::new(scope, key), pulse(10), ms(0));
        };
        for scope in [viewed, retained, gone] {
            reg.note_view(scope);
            request(scope, "kept");
            request(scope, "dropped");
        }
        reg.end_frame_gc(|_| true);
        assert_eq!(reg.entry_count(), 6);

        // Next frame: `viewed` re-runs and only asks for "kept"; `retained` is a memo hit;
        // `gone` unmounted.
        reg.note_view(viewed);
        request(viewed, "kept");
        reg.end_frame_gc(|scope| scope != gone);
        let keys: std::collections::HashSet<_> = reg.entries.borrow().keys().cloned().collect();
        assert_eq!(
            keys,
            [
                AnimationKey::new(viewed, "kept"),
                AnimationKey::new(retained, "kept"),
                AnimationKey::new(retained, "dropped"),
            ]
            .into_iter()
            .collect()
        );
    }

    /// A view that runs twice before a collection owns what its latest run asked for, not the
    /// union of both runs.
    #[test]
    fn the_latest_view_of_a_scope_decides_what_it_owns() {
        let reg = AnimationRegistry::default();
        let scope = ScopeId(2);
        let alert = AnimationKey::new(scope, "alert");
        reg.note_view(scope);
        let _ = reg.pulsing_amount(alert.clone(), pulse(10), ms(0));
        reg.end_frame_gc(|_| true);

        // Two refreshes before the next collection: the first still asks, the second does not.
        reg.note_view(scope);
        let _ = reg.pulsing_amount(alert.clone(), pulse(10), ms(0));
        reg.note_view(scope);
        reg.end_frame_gc(|_| true);
        assert_eq!(reg.entry_count(), 0, "the latest view stopped asking");
    }

    #[test]
    #[should_panic(expected = "different value type")]
    fn reusing_key_with_different_type_panics() {
        let reg = AnimationRegistry::default();
        let _ = reg.transition::<Color>("k".into(), Color::Red, cfg(100));
        let _ = reg.transition::<f32>("k".into(), 0.0, cfg(100));
    }
}

#[cfg(test)]
mod transition_control_tests {
    use super::*;
    use crate::animation::Easing;

    fn key(name: &str) -> AnimationKey {
        AnimationKey::new(ScopeId(0), name.to_owned())
    }
    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }
    fn cfg(n: u64) -> TransitionConfig {
        TransitionConfig {
            duration: ms(n),
            easing: Easing::Linear,
        }
    }
    fn handle(amount: EffectAmount) -> AnimationHandle {
        amount.handle().unwrap()
    }

    #[test]
    fn ordinary_same_target_stays_sticky_but_restart_resets_timing() {
        let reg = AnimationRegistry::default();
        reg.transition(key("k"), 0.0f32, cfg(100));
        reg.transition(key("k"), 1.0f32, cfg(100));
        reg.tick(ms(50), ms(50));
        assert_eq!(reg.transition(key("k"), 1.0f32, cfg(1000)), 0.5);
        reg.tick(ms(25), ms(75));
        assert_eq!(reg.transition(key("k"), 1.0f32, cfg(100)), 0.75);
        reg.restart_transition(key("k"), None, 1.0f32, cfg(100));
        reg.tick(ms(50), ms(125));
        assert_eq!(reg.transition(key("k"), 1.0f32, cfg(100)), 0.875);
        reg.tick(ms(50), ms(175));
        assert_eq!(reg.transition(key("k"), 1.0f32, cfg(100)), 1.0);
        assert!(!reg.has_active());
    }

    #[test]
    fn same_target_with_zero_duration_remains_sticky_until_explicitly_snapped() {
        let reg = AnimationRegistry::default();
        reg.transition(key("k"), 0.0f32, cfg(100));
        reg.transition(key("k"), 1.0f32, cfg(100));
        reg.tick(ms(50), ms(50));
        assert_eq!(reg.transition(key("k"), 1.0f32, cfg(0)), 0.5);
        assert!(reg.has_active_view_transition());
        reg.snap_transition(key("k"), 1.0f32);
        assert_eq!(reg.transition(key("k"), 1.0f32, cfg(100)), 1.0);
        assert!(!reg.has_active());
    }

    #[test]
    fn render_resolved_colors_keep_their_handle_across_reseed_restart_and_snap() {
        let reg = AnimationRegistry::default();
        let Paint::Animated { handle, .. } =
            reg.animated_paint(key("color"), Color::Blue, cfg(100), None)
        else {
            panic!("expected handle");
        };
        reg.restart_transition(key("color"), Some(Color::Red), Color::Blue, cfg(100));
        assert_eq!(reg.resolve_paint(handle), Some(Color::Red));
        let tick = reg.tick(ms(50), ms(50));
        assert!(tick.render_changed);
        assert!(!tick.view_changed);
        let midway = reg.resolve_paint(handle).unwrap();
        assert_ne!(midway, Color::Red);
        assert_ne!(midway, Color::Blue);
        reg.restart_transition(key("color"), None, Color::Blue, cfg(100));
        assert_eq!(reg.resolve_paint(handle), Some(midway));
        reg.tick(ms(100), ms(150));
        assert_eq!(reg.resolve_paint(handle), Some(Color::Blue));
        reg.snap_transition(key("color"), Color::Green);
        assert_eq!(reg.resolve_paint(handle), Some(Color::Green));
        assert!(!reg.has_active());
    }

    #[test]
    fn reseed_and_snap_work_on_new_and_running_keys_and_invalidate_view_memos() {
        let reg = AnimationRegistry::default();
        reg.restart_transition(key("k"), Some(0.2f32), 1.0, cfg(100));
        assert_eq!(reg.transition(key("k"), 1.0f32, cfg(100)), 0.2);
        reg.tick(ms(50), ms(50));
        let generation = reg.generation();
        reg.restart_transition(key("k"), Some(0.0f32), 1.0, cfg(100));
        assert!(reg.generation() > generation);
        assert_eq!(reg.transition(key("k"), 1.0f32, cfg(100)), 0.0);
        reg.tick(ms(100), ms(150));
        assert_eq!(reg.transition(key("k"), 1.0f32, cfg(100)), 1.0);
        reg.restart_transition(key("k"), Some(0.0f32), 1.0, cfg(100));
        let generation = reg.generation();
        reg.snap_transition(key("k"), 1.0f32);
        assert!(reg.generation() > generation);
        assert_eq!(reg.transition(key("k"), 1.0f32, cfg(100)), 1.0);
        assert!(!reg.has_active());
        reg.snap_transition(key("new"), 0.3f32);
        assert_eq!(reg.transition(key("new"), 0.3f32, cfg(100)), 0.3);
    }

    #[test]
    fn controls_preserve_render_handles_and_cadence_without_forcing_views() {
        let reg = AnimationRegistry::default();
        let slot = handle(reg.animated_amount(key("k"), 1.0, cfg(100), Some(ms(80))));
        let generation = reg.generation();
        reg.restart_transition(key("k"), Some(0.0f32), 1.0, cfg(100));
        assert_eq!(reg.resolve_scalar(slot), Some(0.0));
        assert_eq!(reg.active_render_transition_interval(ms(20)), Some(ms(80)));
        let tick = reg.tick(ms(50), ms(50));
        assert!(tick.render_changed);
        assert!(!tick.view_changed);
        assert_eq!(reg.generation(), generation);
        assert_eq!(reg.resolve_scalar(slot), Some(0.5));
        reg.snap_transition(key("k"), 1.0f32);
        assert_eq!(reg.resolve_scalar(slot), Some(1.0));
        assert!(!reg.has_active());
        reg.restart_transition(key("k"), Some(0.0f32), 1.0, cfg(100));
        reg.tick(ms(100), ms(150));
        assert_eq!(reg.resolve_scalar(slot), Some(1.0));
        assert_eq!(
            handle(reg.animated_amount(key("k"), 1.0, cfg(100), None)),
            slot
        );
    }

    #[test]
    fn pulse_handoffs_wake_only_the_controlled_key_and_keep_handle_generations_safe() {
        let reg = AnimationRegistry::default();
        let pulse = EffectPulse::new(0.0, 1.0)
            .period(ms(1000))
            .easing(Easing::Linear)
            .frame_rate(10);
        let slot = handle(reg.pulsing_amount(key("pulse"), pulse, ms(0)));
        let hidden = handle(reg.pulsing_amount(key("hidden"), pulse, ms(0)));
        reg.begin_paint();
        reg.finish_paint();
        assert!(!reg.has_active_render_transition());
        reg.restart_transition(key("pulse"), Some(0.4f32), 1.0, cfg(100));
        assert!(reg.has_active_render_transition());
        reg.tick(ms(50), ms(50));
        assert!((reg.resolve_scalar(slot).unwrap() - 0.7).abs() < 1e-6);
        // Unrelated suspended pulse has not advanced.
        assert_eq!(reg.current_scalar(&key("hidden")), Some(0.0));
        reg.tick(ms(50), ms(100));
        assert_eq!(reg.resolve_scalar(slot), Some(1.0));
        assert_eq!(
            handle(reg.pulsing_amount(key("pulse"), pulse, ms(100))),
            slot
        );
        reg.tick(ms(100), ms(200));
        assert_eq!(reg.resolve_scalar(slot), Some(0.2));
        reg.snap_transition(key("pulse"), 0.8f32);
        assert_eq!(reg.resolve_scalar(slot), Some(0.8));
        reg.note_view(ScopeId(0));
        reg.end_frame_gc(|_| true);
        assert_eq!(reg.resolve_scalar(slot), None);
        assert_eq!(reg.resolve_scalar(hidden), None);
        let new = handle(reg.animated_amount(key("pulse"), 0.0, cfg(100), None));
        assert_ne!(new, slot);
        assert_eq!(reg.resolve_scalar(slot), None);
    }

    #[test]
    #[should_panic(expected = "different value type")]
    fn restarting_a_key_with_the_wrong_type_panics() {
        let reg = AnimationRegistry::default();
        reg.snap_transition(key("k"), Color::Red);
        reg.restart_transition(key("k"), Some(0.0f32), 1.0, cfg(100));
    }

    #[test]
    #[should_panic(expected = "different value type")]
    fn snapping_a_key_with_the_wrong_type_panics() {
        let reg = AnimationRegistry::default();
        reg.transition(key("k"), Color::Red, cfg(100));
        reg.snap_transition(key("k"), 0.0f32);
    }
}
