//! App-owned keyed async resource state layered on [`Command`] and [`TaskPolicy::LatestOnly`].
//!
//! Store a [`Resource<K, V, E>`] directly in component state to manage keyed background loads,
//! refreshes, explicit retries, invalidation, cooperative cancellation, stale-result protection,
//! and bounded LRU caching without introducing a separate executor or hidden global state.

use std::collections::BTreeMap;
use std::fmt;
use std::hash::Hash;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use rustc_hash::FxHashMap;

use crate::callback::{BusyGuard, CancellationToken, CommandLink, Link};
use crate::core::component::{Command, TaskPolicy};

static NEXT_RESOURCE_ID: AtomicU64 = AtomicU64::new(1);

/// Snapshot of a [`Resource`]'s current state for its active key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResourceState<'a, V, E> {
    /// No key has been loaded yet, or the resource was cleared or cancelled before producing data.
    Idle,
    /// Loading the active key with no cached or previous value yet.
    Loading,
    /// The active key has a loaded value and no active fetch or error.
    Ready(&'a V),
    /// Re-fetching the active key while retaining its previous value.
    Refreshing(&'a V),
    /// The latest fetch for the active key failed.
    ///
    /// When a refresh fails, `stale` retains the previous value for the active key so views can
    /// continue showing it alongside the error.
    Error {
        /// Error returned by the failed fetch.
        error: &'a E,
        /// Previous loaded value for the active key, if one was available.
        stale: Option<&'a V>,
    },
}

impl<'a, V, E> ResourceState<'a, V, E> {
    /// The current value for the active key, including stale data during refresh or after a failed
    /// refresh.
    pub fn value(&self) -> Option<&'a V> {
        match self {
            Self::Ready(value)
            | Self::Refreshing(value)
            | Self::Error {
                stale: Some(value), ..
            } => Some(value),
            Self::Idle | Self::Loading | Self::Error { stale: None, .. } => None,
        }
    }

    /// The current error for the active key, if the latest load or refresh failed.
    pub fn error(&self) -> Option<&'a E> {
        match self {
            Self::Error { error, .. } => Some(error),
            _ => None,
        }
    }

    /// Whether no load is active and no value or error is present.
    pub fn is_idle(&self) -> bool {
        matches!(self, Self::Idle)
    }

    /// Whether a load or refresh is currently in flight.
    pub fn is_loading(&self) -> bool {
        matches!(self, Self::Loading | Self::Refreshing(_))
    }

    /// Whether a refresh is in flight with a previous value still available.
    pub fn is_refreshing(&self) -> bool {
        matches!(self, Self::Refreshing(_))
    }

    /// Whether the active key has a settled value with no active load or error.
    pub fn is_ready(&self) -> bool {
        matches!(self, Self::Ready(_))
    }

    /// Whether the latest fetch for the active key failed.
    pub fn is_error(&self) -> bool {
        matches!(self, Self::Error { .. })
    }
}

/// Typed result delivered by a [`Resource`] background command.
///
/// Wrap this in a component message variant and pass it to [`Resource::apply`].
#[derive(Clone)]
pub struct ResourceEvent<K, V, E> {
    token: CancellationToken,
    key: K,
    outcome: Result<V, E>,
}

impl<K: fmt::Debug, V: fmt::Debug, E: fmt::Debug> fmt::Debug for ResourceEvent<K, V, E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResourceEvent")
            .field("key", &self.key)
            .field("outcome", &self.outcome)
            .finish_non_exhaustive()
    }
}

impl<K, V, E> ResourceEvent<K, V, E> {
    /// The key this result was fetched for.
    pub fn key(&self) -> &K {
        &self.key
    }

    /// Whether the fetch succeeded.
    pub fn is_ok(&self) -> bool {
        self.outcome.is_ok()
    }

    /// Whether the fetch failed.
    pub fn is_err(&self) -> bool {
        self.outcome.is_err()
    }

    /// Borrow the fetch outcome before applying it to the owning [`Resource`].
    pub fn result(&self) -> Result<&V, &E> {
        self.outcome.as_ref()
    }
}

/// Background execution handle for [`Resource::load_with`], [`Resource::refresh_with`], and
/// [`Resource::retry_with`].
///
/// Use this when delegating a load to an external async runtime such as Tokio without blocking a
/// command worker thread. Call [`busy`](Self::busy) before spawning detached work and
/// [`finish`](Self::finish) once the result is ready.
pub struct ResourceTask<K, V, E, Msg: Send + 'static> {
    key: K,
    link: CommandLink<Msg>,
    map: Box<dyn FnOnce(ResourceEvent<K, V, E>) -> Msg + Send>,
}

impl<K, V, E, Msg: Send + 'static> ResourceTask<K, V, E, Msg> {
    /// The key to fetch.
    pub fn key(&self) -> &K {
        &self.key
    }

    /// Whether this request has already been cancelled by a newer load, invalidation, or cancel.
    pub fn is_cancelled(&self) -> bool {
        self.link.is_cancelled()
    }

    /// Cooperative cancellation token shared with the owning [`Resource`] and runtime command.
    pub fn cancellation_token(&self) -> CancellationToken {
        self.link.cancellation_token()
    }

    /// Keep automation sessions busy while detached work outlives the command closure.
    pub fn busy(&self) -> BusyGuard {
        self.link.busy()
    }

    /// Deliver the fetch result back to the component unless this request was cancelled.
    ///
    /// Returns `true` when the message was queued and `false` when suppressed by cancellation or
    /// shutdown.
    pub fn finish(self, result: Result<V, E>) -> bool {
        if self.link.is_cancelled() {
            return false;
        }
        let event = ResourceEvent {
            token: self.link.cancellation_token(),
            key: self.key,
            outcome: result,
        };
        self.link.send_if_not_cancelled((self.map)(event))
    }
}

impl<K: fmt::Debug, V, E, Msg: Send + 'static> fmt::Debug for ResourceTask<K, V, E, Msg> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResourceTask")
            .field("key", &self.key)
            .field("cancelled", &self.is_cancelled())
            .finish_non_exhaustive()
    }
}

/// App-owned, single-threaded state helper for keyed async data loading.
///
/// Keep a `Resource<K, V, E>` inside `Component::State`. Calling [`load`](Self::load),
/// [`refresh`](Self::refresh), or [`retry`](Self::retry) returns an optional [`Command`] layered
/// on [`Link::command_keyed`] with [`TaskPolicy::LatestOnly`]. Background work sends a typed
/// [`ResourceEvent<K, V, E>`] back to `Component::update`, where [`apply`](Self::apply) commits
/// only the active, current-generation result.
///
/// # Example
///
/// ```no_run
/// use tui_lipan::prelude::*;
/// use tui_lipan::{Resource, ResourceEvent, ResourceState};
///
/// struct Viewer;
///
/// #[derive(Default)]
/// struct State {
///     selected: u64,
///     detail: Resource<u64, String, String>,
/// }
///
/// enum Msg {
///     Select(u64),
///     Refresh,
///     Retry,
///     DetailLoaded(ResourceEvent<u64, String, String>),
/// }
///
/// impl Component for Viewer {
///     type Properties = ();
///     type State = State;
///     type Message = Msg;
///
///     fn create_state(&self, _props: &()) -> State {
///         State {
///             selected: 1,
///             detail: Resource::new().cache_capacity(16),
///         }
///     }
///
///     fn init(&mut self, ctx: &mut Context<Self>) -> Update {
///         let link = ctx.link().clone();
///         let cmd = ctx.state.detail.load(
///             ctx.state.selected,
///             &link,
///             Msg::DetailLoaded,
///             |id, _cancel| Ok(format!("Record #{id}")),
///         );
///         Update::render_with_command(cmd)
///     }
///
///     fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
///         let link = ctx.link().clone();
///         match msg {
///             Msg::Select(id) => {
///                 ctx.state.selected = id;
///                 let cmd = ctx.state.detail.load(
///                     id,
///                     &link,
///                     Msg::DetailLoaded,
///                     |id, _cancel| Ok(format!("Record #{id}")),
///                 );
///                 Update::render_with_command(cmd)
///             }
///             Msg::Refresh => {
///                 let cmd = ctx.state.detail.refresh(
///                     &link,
///                     Msg::DetailLoaded,
///                     |id, _cancel| Ok(format!("Record #{id} (refreshed)")),
///                 );
///                 Update::render_with_command(cmd)
///             }
///             Msg::Retry => {
///                 let cmd = ctx.state.detail.retry(
///                     &link,
///                     Msg::DetailLoaded,
///                     |id, _cancel| Ok(format!("Record #{id}")),
///                 );
///                 Update::render_with_command(cmd)
///             }
///             Msg::DetailLoaded(event) => {
///                 if ctx.state.detail.apply(event) {
///                     Update::render()
///                 } else {
///                     Update::none()
///                 }
///             }
///         }
///     }
///
///     fn view(&self, ctx: &Context<Self>) -> Element {
///         match ctx.state.detail.state() {
///             ResourceState::Idle => Text::new("Select a record").into(),
///             ResourceState::Loading => Spinner::new().label("Loading...").into(),
///             ResourceState::Ready(body) => Text::new(body.as_str()).into(),
///             ResourceState::Refreshing(body) => {
///                 Text::new(format!("{body} (refreshing...)")).into()
///             }
///             ResourceState::Error { error, .. } => Text::new(format!("Error: {error}")).into(),
///         }
///     }
/// }
/// ```
pub struct Resource<K, V, E> {
    task_key: Arc<str>,
    cache_capacity: usize,
    active: Option<Active<K, V, E>>,
    cache: BoundedCache<K, V>,
}

impl<K, V, E> Default for Resource<K, V, E> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K, V, E> Drop for Resource<K, V, E> {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl<K, V, E> Resource<K, V, E> {
    /// Default maximum number of cached keys kept by [`Resource::new`].
    pub const DEFAULT_CACHE_CAPACITY: usize = 32;

    /// Create an empty resource with a bounded cache of [`Self::DEFAULT_CACHE_CAPACITY`] entries
    /// and a unique default task key.
    pub fn new() -> Self {
        Self::with_capacity(Self::DEFAULT_CACHE_CAPACITY)
    }

    /// Create an empty resource with an explicit cache capacity.
    ///
    /// Pass `0` to disable cross-key caching while still keeping the active key's loaded value.
    pub fn with_capacity(cache_capacity: usize) -> Self {
        let task_id = NEXT_RESOURCE_ID.fetch_add(1, Ordering::Relaxed);
        Self {
            task_key: Arc::from(format!("tui-lipan:resource:{task_id}")),
            cache_capacity,
            active: None,
            cache: BoundedCache::default(),
        }
    }

    /// Set the maximum number of cached keys retained across key switches.
    ///
    /// Pass `0` to disable cross-key caching while keeping the currently active value.
    #[must_use]
    pub fn cache_capacity(mut self, capacity: usize) -> Self
    where
        K: Eq + Hash,
    {
        self.cache_capacity = capacity;
        if capacity == 0 {
            if let Some(active) = &mut self.active
                && matches!(active.value, ActiveValue::Cached)
            {
                let value = self.cache.remove(&active.key);
                active.value = value.map_or(ActiveValue::None, ActiveValue::Local);
            }
            self.cache.clear();
        } else {
            self.cache.trim(capacity);
            if let Some(active) = &mut self.active
                && matches!(active.value, ActiveValue::Cached)
                && !self.cache.contains(&active.key)
            {
                active.value = ActiveValue::None;
            }
        }
        self
    }

    /// Override the [`Link::command_keyed`] key used for [`TaskPolicy::LatestOnly`] coalescing.
    ///
    /// By default each `Resource` mints a unique task key so multiple resources on one component
    /// do not cancel each other. Set a custom key when you want a stable name in logs or devtools.
    #[must_use]
    pub fn task_key(mut self, key: impl Into<Arc<str>>) -> Self {
        self.task_key = key.into();
        self
    }

    /// Maximum number of entries retained in the bounded cache.
    pub fn capacity(&self) -> usize {
        self.cache_capacity
    }

    /// Number of fresh entries currently held in the bounded cache.
    pub fn cached_len(&self) -> usize {
        self.cache.len()
    }

    /// The currently selected key, if any.
    pub fn key(&self) -> Option<&K> {
        self.active.as_ref().map(|active| &active.key)
    }

    /// The error from the latest failed fetch for the active key, if any.
    pub fn error(&self) -> Option<&E> {
        self.active
            .as_ref()
            .and_then(|active| active.error.as_ref())
    }

    /// Whether a load or refresh is currently in flight for the active key.
    pub fn is_loading(&self) -> bool {
        self.active
            .as_ref()
            .is_some_and(Active::has_active_in_flight)
    }

    /// Whether the latest fetch for the active key failed and no new load is in flight.
    pub fn is_error(&self) -> bool {
        self.active
            .as_ref()
            .is_some_and(|active| !active.has_active_in_flight() && active.error.is_some())
    }

    /// Whether the active key has a pending invalidation that has not yet completed a reload
    /// attempt.
    pub fn is_stale(&self) -> bool {
        self.active.as_ref().is_some_and(|active| active.stale)
    }

    /// Cancel any in-flight load for the active key cooperatively.
    ///
    /// Returns `true` when an in-flight load was cancelled. Any late [`ResourceEvent`] from that
    /// load will be ignored by [`apply`](Self::apply).
    pub fn cancel(&mut self) -> bool {
        self.active.as_mut().is_some_and(Active::cancel_in_flight)
    }

    /// Cancel any in-flight load, reset the active key back to [`ResourceState::Idle`], and clear
    /// the cache.
    pub fn clear(&mut self) {
        self.cancel();
        self.active = None;
        self.cache.clear();
    }
}

impl<K: Eq + Hash, V, E> Resource<K, V, E> {
    /// Inspect the active key's state for rendering in `Component::view`.
    pub fn state(&self) -> ResourceState<'_, V, E> {
        let Some(active) = &self.active else {
            return ResourceState::Idle;
        };
        let value = self.active_value(active);
        if active.has_active_in_flight() {
            match value {
                Some(value) => ResourceState::Refreshing(value),
                None => ResourceState::Loading,
            }
        } else if let Some(error) = &active.error {
            ResourceState::Error {
                error,
                stale: value,
            }
        } else if let Some(value) = value {
            ResourceState::Ready(value)
        } else {
            ResourceState::Idle
        }
    }

    /// The current value for the active key, including stale data while refreshing or after a
    /// failed refresh.
    pub fn value(&self) -> Option<&V> {
        self.active
            .as_ref()
            .and_then(|active| self.active_value(active))
    }

    /// Whether the resource is in [`ResourceState::Idle`].
    pub fn is_idle(&self) -> bool {
        self.state().is_idle()
    }

    /// Whether a refresh is in flight while a previous value remains visible.
    pub fn is_refreshing(&self) -> bool {
        self.state().is_refreshing()
    }

    /// Whether the active key is settled in [`ResourceState::Ready`].
    pub fn is_ready(&self) -> bool {
        self.state().is_ready()
    }

    /// Look up a fresh cached value for `key` without changing the active key or recency order.
    pub fn get_cached(&self, key: &K) -> Option<&V> {
        self.cache.get(key)
    }

    /// Whether `key` currently has a fresh entry in the bounded cache.
    pub fn contains_cached(&self, key: &K) -> bool {
        self.cache.contains(key)
    }

    /// Invalidate `key`, evicting it from the fresh cache.
    ///
    /// If `key` is the active key, it is marked stale so the next [`load`](Self::load) refetches,
    /// any currently in-flight pre-invalidation load is cancelled, and any previously loaded value
    /// remains visible until reloaded or switched away.
    ///
    /// Returns `true` if a cached entry was removed, an active key became stale, or an in-flight
    /// load was cancelled.
    pub fn invalidate(&mut self, key: &K) -> bool {
        let mut changed = false;
        let removed = self.cache.remove(key);
        if removed.is_some() {
            changed = true;
        }
        if let Some(active) = &mut self.active
            && &active.key == key
        {
            if matches!(active.value, ActiveValue::Cached) {
                active.value = removed.map_or(ActiveValue::None, ActiveValue::Local);
            }
            if !active.stale {
                active.stale = true;
                changed = true;
            }
            if active.cancel_in_flight() {
                changed = true;
            }
        }
        changed
    }

    /// Clear all cached entries and mark the active key (if any) stale.
    ///
    /// Any in-flight pre-invalidation load is cancelled, while the active key's previously loaded
    /// value remains visible until reloaded or switched away.
    ///
    /// Returns `true` if any cached entry was cleared, the active key became stale, or an
    /// in-flight load was cancelled.
    pub fn invalidate_all(&mut self) -> bool {
        let mut changed = false;
        if let Some(active) = &mut self.active {
            if matches!(active.value, ActiveValue::Cached) {
                let value = self.cache.remove(&active.key);
                active.value = value.map_or(ActiveValue::None, ActiveValue::Local);
                changed = true;
            }
            if !active.stale {
                active.stale = true;
                changed = true;
            }
            if active.cancel_in_flight() {
                changed = true;
            }
        }
        if !self.cache.is_empty() {
            self.cache.clear();
            changed = true;
        }
        changed
    }

    /// Apply a [`ResourceEvent`] delivered from a background command.
    ///
    /// Returns `true` when the event matched the active in-flight request token and key and
    /// updated the resource state. Stale, cancelled, superseded, or foreign-resource events are
    /// ignored and return `false`.
    pub fn apply(&mut self, event: ResourceEvent<K, V, E>) -> bool
    where
        K: Clone,
    {
        let Some(active) = &mut self.active else {
            return false;
        };
        let Some(token) = &active.in_flight else {
            return false;
        };
        if !token.ptr_eq(&event.token) || event.token.is_cancelled() || active.key != event.key {
            return false;
        }

        active.in_flight = None;
        active.stale = false;
        match event.outcome {
            Ok(value) => {
                active.error = None;
                if self.cache_capacity > 0 {
                    self.cache.insert(event.key, value, self.cache_capacity);
                    active.value = ActiveValue::Cached;
                } else {
                    active.value = ActiveValue::Local(value);
                }
            }
            Err(error) => {
                active.error = Some(error);
            }
        }
        true
    }

    /// Select `key` and return a [`Command`] to fetch it when not already fresh or in flight.
    ///
    /// - If `key` is already active and loading, ready (and not invalidated), or failed, this
    ///   returns `None` so repeated calls never loop. Use [`refresh`](Self::refresh) to force a
    ///   reload or [`retry`](Self::retry) to retry a failure.
    /// - If switching to another key that is present in the fresh cache, this switches immediately
    ///   to [`ResourceState::Ready`], cancels any in-flight load for the previous key, and returns
    ///   `None`.
    /// - Otherwise this cancels any superseded load and returns `Some(Command)` scheduled under
    ///   [`TaskPolicy::LatestOnly`].
    #[must_use = "return the command in an `Update` to run the load"]
    pub fn load<Msg, Map, Fetch>(
        &mut self,
        key: K,
        link: &Link<Msg>,
        map: Map,
        fetch: Fetch,
    ) -> Option<Command>
    where
        K: Clone + Send + 'static,
        V: Send + 'static,
        E: Send + 'static,
        Msg: Send + 'static,
        Map: FnOnce(ResourceEvent<K, V, E>) -> Msg + Send + 'static,
        Fetch: FnOnce(&K, &CancellationToken) -> Result<V, E> + Send + 'static,
    {
        self.load_with(key, link, map, move |task| {
            let token = task.cancellation_token();
            let result = fetch(task.key(), &token);
            task.finish(result);
        })
    }

    /// Select `key` and run a custom background starter when a fetch is needed.
    ///
    /// Identical to [`load`](Self::load), but passes a [`ResourceTask`] so callers can spawn
    /// detached work on an external async runtime (such as Tokio) without blocking a worker
    /// thread.
    #[must_use = "return the command in an `Update` to run the load"]
    pub fn load_with<Msg, Map, Start>(
        &mut self,
        key: K,
        link: &Link<Msg>,
        map: Map,
        start: Start,
    ) -> Option<Command>
    where
        K: Clone + Send + 'static,
        V: Send + 'static,
        E: Send + 'static,
        Msg: Send + 'static,
        Map: FnOnce(ResourceEvent<K, V, E>) -> Msg + Send + 'static,
        Start: FnOnce(ResourceTask<K, V, E, Msg>) + Send + 'static,
    {
        if let Some(active) = &self.active
            && active.key == key
        {
            if active.has_active_in_flight() {
                return None;
            }
            if !active.stale {
                if active.error.is_some() {
                    return None;
                }
                if self.active_value(active).is_some() {
                    if matches!(active.value, ActiveValue::Cached) {
                        self.cache.touch(&key);
                    }
                    return None;
                }
            }
            return Some(self.start_active_fetch(link, map, start));
        }

        // Switching to a new key supersedes any previous in-flight request.
        self.cancel();

        if self.cache.touch(&key) {
            self.active = Some(Active {
                key,
                value: ActiveValue::Cached,
                stale: false,
                error: None,
                in_flight: None,
            });
            return None;
        }

        self.active = Some(Active {
            key,
            value: ActiveValue::None,
            stale: false,
            error: None,
            in_flight: None,
        });
        Some(self.start_active_fetch(link, map, start))
    }

    /// Force a re-fetch of the active key, bypassing the cache.
    ///
    /// Keeps any currently loaded value visible in [`ResourceState::Refreshing`] while the new
    /// request runs. Returns `None` when no key is active.
    #[must_use = "return the command in an `Update` to run the load"]
    pub fn refresh<Msg, Map, Fetch>(
        &mut self,
        link: &Link<Msg>,
        map: Map,
        fetch: Fetch,
    ) -> Option<Command>
    where
        K: Clone + Send + 'static,
        V: Send + 'static,
        E: Send + 'static,
        Msg: Send + 'static,
        Map: FnOnce(ResourceEvent<K, V, E>) -> Msg + Send + 'static,
        Fetch: FnOnce(&K, &CancellationToken) -> Result<V, E> + Send + 'static,
    {
        self.refresh_with(link, map, move |task| {
            let token = task.cancellation_token();
            let result = fetch(task.key(), &token);
            task.finish(result);
        })
    }

    /// Force a re-fetch of the active key using a custom [`ResourceTask`] starter.
    #[must_use = "return the command in an `Update` to run the load"]
    pub fn refresh_with<Msg, Map, Start>(
        &mut self,
        link: &Link<Msg>,
        map: Map,
        start: Start,
    ) -> Option<Command>
    where
        K: Clone + Send + 'static,
        V: Send + 'static,
        E: Send + 'static,
        Msg: Send + 'static,
        Map: FnOnce(ResourceEvent<K, V, E>) -> Msg + Send + 'static,
        Start: FnOnce(ResourceTask<K, V, E, Msg>) + Send + 'static,
    {
        self.active.as_ref()?;
        Some(self.start_active_fetch(link, map, start))
    }

    /// Explicitly retry the active key if and only if it is currently in [`ResourceState::Error`].
    ///
    /// Returns `None` when the resource is idle, loading, refreshing, or ready.
    #[must_use = "return the command in an `Update` to run the load"]
    pub fn retry<Msg, Map, Fetch>(
        &mut self,
        link: &Link<Msg>,
        map: Map,
        fetch: Fetch,
    ) -> Option<Command>
    where
        K: Clone + Send + 'static,
        V: Send + 'static,
        E: Send + 'static,
        Msg: Send + 'static,
        Map: FnOnce(ResourceEvent<K, V, E>) -> Msg + Send + 'static,
        Fetch: FnOnce(&K, &CancellationToken) -> Result<V, E> + Send + 'static,
    {
        self.retry_with(link, map, move |task| {
            let token = task.cancellation_token();
            let result = fetch(task.key(), &token);
            task.finish(result);
        })
    }

    /// Explicitly retry a failed active key using a custom [`ResourceTask`] starter.
    #[must_use = "return the command in an `Update` to run the load"]
    pub fn retry_with<Msg, Map, Start>(
        &mut self,
        link: &Link<Msg>,
        map: Map,
        start: Start,
    ) -> Option<Command>
    where
        K: Clone + Send + 'static,
        V: Send + 'static,
        E: Send + 'static,
        Msg: Send + 'static,
        Map: FnOnce(ResourceEvent<K, V, E>) -> Msg + Send + 'static,
        Start: FnOnce(ResourceTask<K, V, E, Msg>) + Send + 'static,
    {
        let active = self.active.as_ref()?;
        if active.has_active_in_flight() || active.error.is_none() {
            return None;
        }
        Some(self.start_active_fetch(link, map, start))
    }

    fn active_value<'a>(&'a self, active: &'a Active<K, V, E>) -> Option<&'a V> {
        match &active.value {
            ActiveValue::None => None,
            ActiveValue::Cached => self.cache.get(&active.key),
            ActiveValue::Local(value) => Some(value),
        }
    }

    fn start_active_fetch<Msg, Map, Start>(
        &mut self,
        link: &Link<Msg>,
        map: Map,
        start: Start,
    ) -> Command
    where
        K: Clone + Send + 'static,
        V: Send + 'static,
        E: Send + 'static,
        Msg: Send + 'static,
        Map: FnOnce(ResourceEvent<K, V, E>) -> Msg + Send + 'static,
        Start: FnOnce(ResourceTask<K, V, E, Msg>) + Send + 'static,
    {
        self.cancel();
        let token = CancellationToken::default();

        let active = self
            .active
            .as_mut()
            .expect("start_active_fetch requires an active key");
        active.error = None;
        active.in_flight = Some(token.clone());

        let key = active.key.clone();
        let task_key = Arc::clone(&self.task_key);

        link.command_keyed_with_token(task_key, TaskPolicy::LatestOnly, token, move |cmd_link| {
            if cmd_link.is_cancelled() {
                return;
            }
            let task = ResourceTask {
                key,
                link: cmd_link,
                map: Box::new(map),
            };
            start(task);
        })
    }
}

impl<K: Eq + Hash + fmt::Debug, V: fmt::Debug, E: fmt::Debug> fmt::Debug for Resource<K, V, E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Resource")
            .field("task_key", &self.task_key)
            .field("key", &self.key())
            .field("state", &self.state())
            .field("stale", &self.is_stale())
            .field("capacity", &self.cache_capacity)
            .field("cached_len", &self.cache.len())
            .finish_non_exhaustive()
    }
}

struct Active<K, V, E> {
    key: K,
    value: ActiveValue<V>,
    stale: bool,
    error: Option<E>,
    in_flight: Option<CancellationToken>,
}

impl<K, V, E> Active<K, V, E> {
    fn has_active_in_flight(&self) -> bool {
        self.in_flight
            .as_ref()
            .is_some_and(|token| !token.is_cancelled())
    }

    fn cancel_in_flight(&mut self) -> bool {
        let Some(token) = self.in_flight.take() else {
            return false;
        };
        if token.is_cancelled() {
            return false;
        }
        token.cancel();
        true
    }
}

enum ActiveValue<V> {
    None,
    Cached,
    Local(V),
}

struct BoundedCache<K, V> {
    entries: FxHashMap<K, CacheSlot<V>>,
    order: BTreeMap<u64, K>,
    next_seq: u64,
}

struct CacheSlot<V> {
    value: V,
    seq: u64,
}

impl<K, V> Default for BoundedCache<K, V> {
    fn default() -> Self {
        Self {
            entries: FxHashMap::default(),
            order: BTreeMap::new(),
            next_seq: 0,
        }
    }
}

impl<K, V> BoundedCache<K, V> {
    fn len(&self) -> usize {
        self.entries.len()
    }

    fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
    }
}

impl<K: Eq + Hash, V> BoundedCache<K, V> {
    fn get(&self, key: &K) -> Option<&V> {
        self.entries.get(key).map(|slot| &slot.value)
    }

    fn contains(&self, key: &K) -> bool {
        self.entries.contains_key(key)
    }

    fn remove(&mut self, key: &K) -> Option<V> {
        let slot = self.entries.remove(key)?;
        self.order.remove(&slot.seq);
        Some(slot.value)
    }

    fn trim(&mut self, capacity: usize) {
        while self.entries.len() > capacity {
            let Some((_, oldest_key)) = self.order.pop_first() else {
                break;
            };
            self.entries.remove(&oldest_key);
        }
    }
}

impl<K: Clone + Eq + Hash, V> BoundedCache<K, V> {
    fn touch(&mut self, key: &K) -> bool {
        let Some(slot) = self.entries.get_mut(key) else {
            return false;
        };
        let old_seq = slot.seq;
        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1);
        slot.seq = seq;
        self.order.remove(&old_seq);
        self.order.insert(seq, key.clone());
        true
    }

    fn insert(&mut self, key: K, value: V, capacity: usize) {
        if capacity == 0 {
            return;
        }
        if let Some(slot) = self.entries.get_mut(&key) {
            let old_seq = slot.seq;
            let seq = self.next_seq;
            self.next_seq = self.next_seq.wrapping_add(1);
            slot.value = value;
            slot.seq = seq;
            self.order.remove(&old_seq);
            self.order.insert(seq, key);
            return;
        }
        while self.entries.len() >= capacity {
            let Some((_, oldest_key)) = self.order.pop_first() else {
                break;
            };
            self.entries.remove(&oldest_key);
        }
        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1);
        self.order.insert(seq, key.clone());
        self.entries.insert(key, CacheSlot { value, seq });
    }
}
