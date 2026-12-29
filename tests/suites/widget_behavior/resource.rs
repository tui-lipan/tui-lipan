#[allow(dead_code)]
#[path = "../../../examples/async_resource.rs"]
mod recipe;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use tui_lipan::prelude::*;
use tui_lipan::{
    AutomationOptions, AutomationSession, CancellationToken, Resource, ResourceEvent,
    ResourceState, ResourceTask, Selector, TestBackend, WaitCondition,
};

const TIMEOUT: Duration = Duration::from_secs(5);

fn wait_for<C: Component>(
    backend: &mut TestBackend<C>,
    what: &str,
    ready: impl Fn(&C::State) -> bool,
) {
    let deadline = Instant::now() + TIMEOUT;
    while !ready(backend.state()) {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(1));
        backend.pump().unwrap();
    }
}

fn wait_for_text<C: Component>(backend: &mut TestBackend<C>, text: &str) {
    let deadline = Instant::now() + TIMEOUT;
    while !backend.capture_frame().plain_text().contains(text) {
        assert!(Instant::now() < deadline, "timed out waiting for `{text}`");
        std::thread::sleep(Duration::from_millis(1));
        backend.pump().unwrap();
    }
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyMods::default())
}

/// Non-Clone value type to verify `Resource<K, V, E>` never requires `V: Clone`.
#[derive(Debug, PartialEq, Eq)]
struct NonCloneValue {
    key: u32,
    revision: usize,
}

type FetchFn = Arc<
    dyn Fn(&u32, &CancellationToken) -> std::result::Result<NonCloneValue, String> + Send + Sync,
>;

struct Harness {
    capacity: usize,
    fetcher: FetchFn,
    fetches: Arc<AtomicUsize>,
}

struct HarnessState {
    resource: Resource<u32, NonCloneValue, String>,
    held: Vec<ResourceEvent<u32, NonCloneValue, String>>,
    hold_events: bool,
    last_applied: Option<bool>,
}

enum HarnessMsg {
    Load(u32),
    Refresh,
    Retry,
    Invalidate(u32),
    InvalidateAll,
    Cancel,
    Clear,
    Event(ResourceEvent<u32, NonCloneValue, String>),
}

impl Harness {
    fn new(capacity: usize, fetcher: FetchFn) -> Self {
        Self {
            capacity,
            fetcher,
            fetches: Arc::new(AtomicUsize::new(0)),
        }
    }

    fn make_fetch(
        &self,
    ) -> impl FnOnce(&u32, &CancellationToken) -> std::result::Result<NonCloneValue, String>
    + Send
    + 'static {
        let fetcher = Arc::clone(&self.fetcher);
        let fetches = Arc::clone(&self.fetches);
        move |key, cancel| {
            fetches.fetch_add(1, Ordering::AcqRel);
            fetcher(key, cancel)
        }
    }
}

impl Component for Harness {
    type Properties = ();
    type State = HarnessState;
    type Message = HarnessMsg;

    fn create_state(&self, _props: &()) -> HarnessState {
        HarnessState {
            resource: Resource::with_capacity(self.capacity),
            held: Vec::new(),
            hold_events: false,
            last_applied: None,
        }
    }

    fn update(&mut self, msg: HarnessMsg, ctx: &mut Context<Self>) -> Update {
        let link = ctx.link().clone();
        match msg {
            HarnessMsg::Load(key) => {
                let cmd = ctx
                    .state
                    .resource
                    .load(key, &link, HarnessMsg::Event, self.make_fetch());
                Update::render_with_command(cmd)
            }
            HarnessMsg::Refresh => {
                let cmd = ctx
                    .state
                    .resource
                    .refresh(&link, HarnessMsg::Event, self.make_fetch());
                Update::render_with_command(cmd)
            }
            HarnessMsg::Retry => {
                let cmd = ctx
                    .state
                    .resource
                    .retry(&link, HarnessMsg::Event, self.make_fetch());
                Update::render_with_command(cmd)
            }
            HarnessMsg::Invalidate(key) => {
                ctx.state.resource.invalidate(&key);
                Update::render()
            }
            HarnessMsg::InvalidateAll => {
                ctx.state.resource.invalidate_all();
                Update::render()
            }
            HarnessMsg::Cancel => {
                ctx.state.resource.cancel();
                Update::render()
            }
            HarnessMsg::Clear => {
                ctx.state.resource.clear();
                Update::render()
            }
            HarnessMsg::Event(event) => {
                if ctx.state.hold_events {
                    ctx.state.held.push(event);
                    Update::none()
                } else {
                    let applied = ctx.state.resource.apply(event);
                    ctx.state.last_applied = Some(applied);
                    if applied {
                        Update::render()
                    } else {
                        Update::none()
                    }
                }
            }
        }
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        Text::new("harness").into()
    }
}

#[test]
fn keyed_load_lifecycle_deduplicates_and_caches_with_lru_eviction() {
    let counter = Arc::new(AtomicUsize::new(0));
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Arc::new(Mutex::new(release_rx));
    let gate_first = Arc::new(AtomicBool::new(true));

    let fetcher: FetchFn = {
        let counter = Arc::clone(&counter);
        let gate_first = Arc::clone(&gate_first);
        Arc::new(move |key, _cancel| {
            let revision = counter.fetch_add(1, Ordering::AcqRel) + 1;
            if gate_first.swap(false, Ordering::AcqRel) {
                let _ = started_tx.send(());
                let _ = release_rx.lock().unwrap().recv_timeout(TIMEOUT);
            }
            Ok(NonCloneValue {
                key: *key,
                revision,
            })
        })
    };

    let mut backend = TestBackend::new(Harness::new(2, fetcher));
    assert_eq!(backend.state().resource.state(), ResourceState::Idle);
    assert_eq!(backend.state().resource.key(), None);

    // Load key 1 -> Loading (gated deterministically).
    backend.dispatch(HarnessMsg::Load(1)).unwrap();
    started_rx
        .recv_timeout(TIMEOUT)
        .expect("key 1 fetch should start");
    assert!(backend.state().resource.is_loading());
    // Repeated load for the same in-flight key is a no-op (no duplicate fetch).
    backend.dispatch(HarnessMsg::Load(1)).unwrap();
    release_tx.send(()).unwrap();
    wait_for(&mut backend, "key 1 ready", |s| s.resource.is_ready());
    assert_eq!(backend.component().fetches.load(Ordering::Acquire), 1);
    assert_eq!(
        backend.state().resource.value(),
        Some(&NonCloneValue {
            key: 1,
            revision: 1
        })
    );
    assert_eq!(backend.state().resource.cached_len(), 1);

    // Repeated load for an already-ready active key is also a no-op.
    backend.dispatch(HarnessMsg::Load(1)).unwrap();
    assert_eq!(backend.component().fetches.load(Ordering::Acquire), 1);

    // Load key 2 -> both 1 and 2 are cached (capacity 2).
    backend.dispatch(HarnessMsg::Load(2)).unwrap();
    wait_for(&mut backend, "key 2 ready", |s| {
        s.resource.key() == Some(&2) && s.resource.is_ready()
    });
    assert_eq!(backend.component().fetches.load(Ordering::Acquire), 2);
    assert_eq!(backend.state().resource.cached_len(), 2);
    assert!(backend.state().resource.contains_cached(&1));
    assert!(backend.state().resource.contains_cached(&2));

    // Switch back to key 1 -> instant cache hit, promotes key 1 to MRU without fetching.
    backend.dispatch(HarnessMsg::Load(1)).unwrap();
    assert_eq!(
        backend.state().resource.state(),
        ResourceState::Ready(&NonCloneValue {
            key: 1,
            revision: 1
        })
    );
    assert_eq!(backend.component().fetches.load(Ordering::Acquire), 2);

    // Load key 3 -> evicts LRU key 2, keeps MRU key 1 and new key 3.
    backend.dispatch(HarnessMsg::Load(3)).unwrap();
    wait_for(&mut backend, "key 3 ready", |s| {
        s.resource.key() == Some(&3) && s.resource.is_ready()
    });
    assert_eq!(backend.component().fetches.load(Ordering::Acquire), 3);
    assert_eq!(backend.state().resource.cached_len(), 2);
    assert!(backend.state().resource.contains_cached(&1));
    assert!(!backend.state().resource.contains_cached(&2));
    assert!(backend.state().resource.contains_cached(&3));

    // Key 1 is still cached; key 2 is a cache miss and fetches again.
    backend.dispatch(HarnessMsg::Load(1)).unwrap();
    assert!(backend.state().resource.is_ready());
    assert_eq!(backend.component().fetches.load(Ordering::Acquire), 3);

    backend.dispatch(HarnessMsg::Load(2)).unwrap();
    wait_for(&mut backend, "key 2 reloaded", |s| {
        s.resource.key() == Some(&2) && s.resource.is_ready()
    });
    assert_eq!(backend.component().fetches.load(Ordering::Acquire), 4);
    assert_eq!(
        backend.state().resource.value(),
        Some(&NonCloneValue {
            key: 2,
            revision: 4
        })
    );
}

#[test]
fn zero_cache_capacity_keeps_active_value_without_caching_previous_keys() {
    let counter = Arc::new(AtomicUsize::new(0));
    let fetcher: FetchFn = {
        let counter = Arc::clone(&counter);
        Arc::new(move |key, _cancel| {
            let revision = counter.fetch_add(1, Ordering::AcqRel) + 1;
            Ok(NonCloneValue {
                key: *key,
                revision,
            })
        })
    };

    let mut backend = TestBackend::new(Harness::new(0, fetcher));
    backend.dispatch(HarnessMsg::Load(10)).unwrap();
    wait_for(&mut backend, "key 10 ready", |s| s.resource.is_ready());
    assert_eq!(backend.state().resource.cached_len(), 0);
    assert_eq!(backend.state().resource.get_cached(&10), None);
    assert_eq!(
        backend.state().resource.value(),
        Some(&NonCloneValue {
            key: 10,
            revision: 1
        })
    );

    backend.dispatch(HarnessMsg::Load(20)).unwrap();
    wait_for(&mut backend, "key 20 ready", |s| {
        s.resource.key() == Some(&20) && s.resource.is_ready()
    });

    // Returning to key 10 must refetch because cache capacity is 0.
    backend.dispatch(HarnessMsg::Load(10)).unwrap();
    wait_for(&mut backend, "key 10 refetched", |s| {
        s.resource.key() == Some(&10) && s.resource.is_ready()
    });
    assert_eq!(
        backend.state().resource.value(),
        Some(&NonCloneValue {
            key: 10,
            revision: 3
        })
    );
}

#[test]
fn rapid_key_switch_cancels_superseded_load_and_ignores_stale_events() {
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Arc::new(Mutex::new(release_rx));
    let saw_cancel = Arc::new(AtomicBool::new(false));

    let fetcher: FetchFn = {
        let saw_cancel = Arc::clone(&saw_cancel);
        Arc::new(move |key, cancel| {
            if *key == 1 {
                let _ = started_tx.send(());
                let _ = release_rx.lock().unwrap().recv_timeout(TIMEOUT);
                if cancel.is_cancelled() {
                    saw_cancel.store(true, Ordering::Release);
                }
                Ok(NonCloneValue {
                    key: 1,
                    revision: 1,
                })
            } else {
                Ok(NonCloneValue {
                    key: *key,
                    revision: 2,
                })
            }
        })
    };

    let mut backend = TestBackend::new(Harness::new(4, fetcher));
    backend.dispatch(HarnessMsg::Load(1)).unwrap();
    started_rx
        .recv_timeout(TIMEOUT)
        .expect("key 1 fetch should start");

    // Supersede key 1 with key 2 while key 1 is blocked.
    backend.dispatch(HarnessMsg::Load(2)).unwrap();
    assert_eq!(backend.state().resource.key(), Some(&2));
    assert!(backend.state().resource.is_loading());

    // Release key 1 so it observes cancellation and allows LatestOnly to run key 2.
    release_tx.send(()).unwrap();
    wait_for(&mut backend, "key 2 ready", |s| {
        s.resource.key() == Some(&2) && s.resource.is_ready()
    });
    assert!(
        saw_cancel.load(Ordering::Acquire),
        "superseded key 1 token must be cancelled"
    );
    assert_eq!(
        backend.state().resource.value(),
        Some(&NonCloneValue {
            key: 2,
            revision: 2
        })
    );
    assert!(!backend.state().resource.contains_cached(&1));

    // Also verify out-of-order / stale ResourceEvent rejection even if an event was already queued
    // before the key switched.
    backend.state_mut().hold_events = true;
    backend.dispatch(HarnessMsg::Load(3)).unwrap();
    wait_for(&mut backend, "held event for key 3", |s| s.held.len() == 1);
    let stale_key3 = backend.state_mut().held.remove(0);

    // Switch back to cached key 2 (no new command), then try applying the held stale event for 3.
    backend.state_mut().hold_events = false;
    backend.dispatch(HarnessMsg::Load(2)).unwrap();
    assert!(backend.state().resource.is_ready());
    assert!(!backend.state_mut().resource.apply(stale_key3));
    assert_eq!(backend.state().resource.key(), Some(&2));
    assert!(!backend.state().resource.contains_cached(&3));
}

#[test]
fn refresh_retains_stale_data_and_explicit_retry_recovers_from_error() {
    let attempts = Arc::new(Mutex::new(HashMap::<u32, usize>::new()));
    let (gate_tx, gate_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Arc::new(Mutex::new(release_rx));
    let gate_next = Arc::new(AtomicBool::new(false));

    let fetcher: FetchFn = {
        let attempts = Arc::clone(&attempts);
        let gate_next = Arc::clone(&gate_next);
        Arc::new(move |key, _cancel| {
            let count = {
                let mut map = attempts.lock().unwrap();
                let count = map.entry(*key).or_insert(0);
                *count += 1;
                *count
            };
            if gate_next.swap(false, Ordering::AcqRel) {
                let _ = gate_tx.send(());
                let _ = release_rx.lock().unwrap().recv_timeout(TIMEOUT);
            }
            match (*key, count) {
                // Key 1: succeeds first, fails on first refresh, succeeds on retry.
                (1, 1) => Ok(NonCloneValue {
                    key: 1,
                    revision: 1,
                }),
                (1, 2) => Err("temporary refresh failure".to_owned()),
                (1, 3) => Ok(NonCloneValue {
                    key: 1,
                    revision: 3,
                }),
                // Key 2: fails initial load, succeeds on retry.
                (2, 1) => Err("initial failure".to_owned()),
                (2, 2) => Ok(NonCloneValue {
                    key: 2,
                    revision: 2,
                }),
                _ => unreachable!("unexpected attempt ({key}, {count})"),
            }
        })
    };

    let mut backend = TestBackend::new(Harness::new(4, fetcher));

    // Initial load of key 1 succeeds.
    backend.dispatch(HarnessMsg::Load(1)).unwrap();
    wait_for(&mut backend, "key 1 ready", |s| s.resource.is_ready());
    // Retry on Ready is a no-op.
    backend.dispatch(HarnessMsg::Retry).unwrap();
    assert_eq!(backend.component().fetches.load(Ordering::Acquire), 1);

    // Refresh key 1: stays Refreshing(&v) while in flight, then fails keeping stale value.
    gate_next.store(true, Ordering::Release);
    backend.dispatch(HarnessMsg::Refresh).unwrap();
    gate_rx.recv_timeout(TIMEOUT).expect("refresh should start");
    assert_eq!(
        backend.state().resource.state(),
        ResourceState::Refreshing(&NonCloneValue {
            key: 1,
            revision: 1
        })
    );
    release_tx.send(()).unwrap();
    wait_for(&mut backend, "key 1 refresh error", |s| {
        s.resource.is_error()
    });
    assert_eq!(
        backend.state().resource.state(),
        ResourceState::Error {
            error: &"temporary refresh failure".to_owned(),
            stale: Some(&NonCloneValue {
                key: 1,
                revision: 1
            }),
        }
    );
    assert_eq!(
        backend.state().resource.value(),
        Some(&NonCloneValue {
            key: 1,
            revision: 1
        })
    );

    // Calling load(1) while settled in Error must NOT auto-retry.
    backend.dispatch(HarnessMsg::Load(1)).unwrap();
    assert!(backend.state().resource.is_error());
    assert_eq!(backend.component().fetches.load(Ordering::Acquire), 2);

    // Explicit retry keeps stale value visible as Refreshing, then settles to revision 3.
    gate_next.store(true, Ordering::Release);
    backend.dispatch(HarnessMsg::Retry).unwrap();
    gate_rx.recv_timeout(TIMEOUT).expect("retry should start");
    assert_eq!(
        backend.state().resource.state(),
        ResourceState::Refreshing(&NonCloneValue {
            key: 1,
            revision: 1
        })
    );
    release_tx.send(()).unwrap();
    wait_for(&mut backend, "key 1 recovered", |s| s.resource.is_ready());
    assert_eq!(
        backend.state().resource.value(),
        Some(&NonCloneValue {
            key: 1,
            revision: 3
        })
    );

    // Initial load failure on key 2 has stale: None, and retry recovers cleanly.
    backend.dispatch(HarnessMsg::Load(2)).unwrap();
    wait_for(&mut backend, "key 2 initial error", |s| {
        s.resource.is_error()
    });
    assert_eq!(
        backend.state().resource.state(),
        ResourceState::Error {
            error: &"initial failure".to_owned(),
            stale: None,
        }
    );
    gate_next.store(true, Ordering::Release);
    backend.dispatch(HarnessMsg::Retry).unwrap();
    gate_rx
        .recv_timeout(TIMEOUT)
        .expect("key 2 retry should start");
    assert_eq!(backend.state().resource.state(), ResourceState::Loading);
    release_tx.send(()).unwrap();
    wait_for(&mut backend, "key 2 recovered", |s| s.resource.is_ready());
    assert_eq!(
        backend.state().resource.value(),
        Some(&NonCloneValue {
            key: 2,
            revision: 2
        })
    );
}

#[test]
fn invalidation_evicts_cache_cancels_pre_invalidation_load_and_triggers_reload() {
    let counter = Arc::new(AtomicUsize::new(0));
    let (gate_started_tx, gate_started_rx) = mpsc::channel();
    let (gate_release_tx, gate_release_rx) = mpsc::channel();
    let gate_release_rx = Arc::new(Mutex::new(gate_release_rx));
    let gate_third = Arc::new(AtomicBool::new(false));
    let third_cancelled = Arc::new(AtomicBool::new(false));

    let fetcher: FetchFn = {
        let counter = Arc::clone(&counter);
        let gate_third = Arc::clone(&gate_third);
        let third_cancelled = Arc::clone(&third_cancelled);
        Arc::new(move |key, cancel| {
            let revision = counter.fetch_add(1, Ordering::AcqRel) + 1;
            if gate_third.swap(false, Ordering::AcqRel) {
                let _ = gate_started_tx.send(());
                let _ = gate_release_rx.lock().unwrap().recv_timeout(TIMEOUT);
                if cancel.is_cancelled() {
                    third_cancelled.store(true, Ordering::Release);
                }
            }
            Ok(NonCloneValue {
                key: *key,
                revision,
            })
        })
    };

    let mut backend = TestBackend::new(Harness::new(4, fetcher));
    backend.dispatch(HarnessMsg::Load(1)).unwrap();
    wait_for(&mut backend, "key 1 ready", |s| s.resource.is_ready());
    backend.dispatch(HarnessMsg::Load(2)).unwrap();
    wait_for(&mut backend, "key 2 ready", |s| {
        s.resource.key() == Some(&2) && s.resource.is_ready()
    });

    // Invalidating inactive key 1 evicts it from cache without disturbing active key 2.
    backend.dispatch(HarnessMsg::Invalidate(1)).unwrap();
    assert!(!backend.state().resource.contains_cached(&1));
    assert!(backend.state().resource.contains_cached(&2));
    assert!(!backend.state().resource.is_stale());

    // Invalidating active key 2 removes it from cache, marks it stale, and keeps value visible.
    backend.dispatch(HarnessMsg::Invalidate(2)).unwrap();
    assert!(!backend.state().resource.contains_cached(&2));
    assert!(backend.state().resource.is_stale());
    assert_eq!(
        backend.state().resource.state(),
        ResourceState::Ready(&NonCloneValue {
            key: 2,
            revision: 2
        })
    );

    // Calling load(2) on an invalidated active key starts a refresh; calling invalidate(2) while
    // that refresh is in flight cancels the pre-invalidation load.
    gate_third.store(true, Ordering::Release);
    backend.dispatch(HarnessMsg::Load(2)).unwrap();
    assert_eq!(
        backend.state().resource.state(),
        ResourceState::Refreshing(&NonCloneValue {
            key: 2,
            revision: 2
        })
    );
    gate_started_rx
        .recv_timeout(TIMEOUT)
        .expect("refresh should start");

    backend.dispatch(HarnessMsg::Invalidate(2)).unwrap();
    assert!(!backend.state().resource.is_loading());
    assert!(backend.state().resource.is_stale());
    gate_release_tx.send(()).unwrap();

    // Post-invalidation load fetches fresh revision 4 and clears stale flag.
    backend.dispatch(HarnessMsg::Load(2)).unwrap();
    wait_for(&mut backend, "key 2 post-invalidation ready", |s| {
        s.resource.is_ready() && !s.resource.is_stale()
    });
    assert!(
        third_cancelled.load(Ordering::Acquire),
        "pre-invalidation load must be cancelled"
    );
    assert_eq!(
        backend.state().resource.value(),
        Some(&NonCloneValue {
            key: 2,
            revision: 4
        })
    );

    // invalidate_all clears cache and marks active key stale.
    backend.dispatch(HarnessMsg::InvalidateAll).unwrap();
    assert_eq!(backend.state().resource.cached_len(), 0);
    assert!(backend.state().resource.is_stale());
}

#[test]
fn failed_reload_after_invalidation_consumes_stale_and_requires_explicit_retry() {
    let attempts = Arc::new(AtomicUsize::new(0));
    let fetcher: FetchFn = {
        let attempts = Arc::clone(&attempts);
        Arc::new(
            move |key, _cancel| match attempts.fetch_add(1, Ordering::AcqRel) + 1 {
                1 => Ok(NonCloneValue {
                    key: *key,
                    revision: 1,
                }),
                2 => Err("reload after invalidate failed".to_owned()),
                3 => Ok(NonCloneValue {
                    key: *key,
                    revision: 3,
                }),
                n => unreachable!("unexpected attempt {n}"),
            },
        )
    };

    let mut backend = TestBackend::new(Harness::new(4, fetcher));
    backend.dispatch(HarnessMsg::Load(1)).unwrap();
    wait_for(&mut backend, "initial load ready", |s| {
        s.resource.is_ready()
    });
    assert_eq!(backend.component().fetches.load(Ordering::Acquire), 1);

    // Invalidate -> load -> failure must consume the invalidation flag.
    backend.dispatch(HarnessMsg::Invalidate(1)).unwrap();
    assert!(backend.state().resource.is_stale());
    backend.dispatch(HarnessMsg::Load(1)).unwrap();
    wait_for(&mut backend, "invalidated reload error", |s| {
        s.resource.is_error()
    });
    assert!(!backend.state().resource.is_stale());
    assert_eq!(backend.component().fetches.load(Ordering::Acquire), 2);
    assert_eq!(
        backend.state().resource.state(),
        ResourceState::Error {
            error: &"reload after invalidate failed".to_owned(),
            stale: Some(&NonCloneValue {
                key: 1,
                revision: 1
            }),
        }
    );

    // Repeated load(1) must NOT start another fetch (no retry loop).
    backend.dispatch(HarnessMsg::Load(1)).unwrap();
    assert!(backend.state().resource.is_error());
    assert_eq!(backend.component().fetches.load(Ordering::Acquire), 2);

    // Only explicit retry restarts and recovers.
    backend.dispatch(HarnessMsg::Retry).unwrap();
    wait_for(&mut backend, "retry recovered", |s| s.resource.is_ready());
    assert_eq!(backend.component().fetches.load(Ordering::Acquire), 3);
    assert_eq!(
        backend.state().resource.value(),
        Some(&NonCloneValue {
            key: 1,
            revision: 3
        })
    );
}

#[test]
fn shared_custom_task_key_external_cancellation_unblocks_state_and_load() {
    struct SharedTaskKeyComponent {
        first_started: mpsc::Sender<()>,
        first_release: Arc<Mutex<mpsc::Receiver<()>>>,
        first_attempts: Arc<AtomicUsize>,
    }

    struct SharedTaskKeyState {
        first: Resource<u32, String, String>,
        second: Resource<u32, String, String>,
    }

    enum SharedTaskKeyMsg {
        LoadFirst,
        LoadSecond,
        First(ResourceEvent<u32, String, String>),
        Second(ResourceEvent<u32, String, String>),
    }

    impl Component for SharedTaskKeyComponent {
        type Properties = ();
        type State = SharedTaskKeyState;
        type Message = SharedTaskKeyMsg;

        fn create_state(&self, _props: &()) -> SharedTaskKeyState {
            SharedTaskKeyState {
                first: Resource::new().task_key("shared-pool"),
                second: Resource::new().task_key("shared-pool"),
            }
        }

        fn update(&mut self, msg: SharedTaskKeyMsg, ctx: &mut Context<Self>) -> Update {
            let link = ctx.link().clone();
            match msg {
                SharedTaskKeyMsg::LoadFirst => {
                    let started = self.first_started.clone();
                    let release = Arc::clone(&self.first_release);
                    let attempts = Arc::clone(&self.first_attempts);
                    let cmd = ctx.state.first.load(
                        1,
                        &link,
                        SharedTaskKeyMsg::First,
                        move |key, cancel| {
                            let attempt = attempts.fetch_add(1, Ordering::AcqRel) + 1;
                            if attempt == 1 {
                                let _ = started.send(());
                                let _ = release.lock().unwrap().recv_timeout(TIMEOUT);
                            }
                            if cancel.is_cancelled() {
                                return Err("cancelled".to_owned());
                            }
                            Ok(format!("first-{key}-v{attempt}"))
                        },
                    );
                    Update::render_with_command(cmd)
                }
                SharedTaskKeyMsg::LoadSecond => {
                    let cmd = ctx.state.second.load(
                        2,
                        &link,
                        SharedTaskKeyMsg::Second,
                        |key, _cancel| Ok(format!("second-{key}")),
                    );
                    Update::render_with_command(cmd)
                }
                SharedTaskKeyMsg::First(event) => {
                    if ctx.state.first.apply(event) {
                        Update::render()
                    } else {
                        Update::none()
                    }
                }
                SharedTaskKeyMsg::Second(event) => {
                    if ctx.state.second.apply(event) {
                        Update::render()
                    } else {
                        Update::none()
                    }
                }
            }
        }

        fn view(&self, _ctx: &Context<Self>) -> Element {
            Text::new("shared-task-key").into()
        }
    }

    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let mut backend = TestBackend::new(SharedTaskKeyComponent {
        first_started: started_tx,
        first_release: Arc::new(Mutex::new(release_rx)),
        first_attempts: Arc::new(AtomicUsize::new(0)),
    });

    // Start first.load(1) and hold it active on the shared task key.
    backend.dispatch(SharedTaskKeyMsg::LoadFirst).unwrap();
    started_rx
        .recv_timeout(TIMEOUT)
        .expect("first fetch should start");
    assert!(backend.state().first.is_loading());
    assert_eq!(backend.state().first.state(), ResourceState::Loading);

    // second.load(2) shares "shared-pool" under LatestOnly and cancels first's token.
    backend.dispatch(SharedTaskKeyMsg::LoadSecond).unwrap();
    release_tx.send(()).unwrap();
    wait_for(&mut backend, "second resource ready", |s| {
        s.second.is_ready()
    });
    assert_eq!(
        backend.state().second.value().map(String::as_str),
        Some("second-2")
    );

    // First received no completion, yet must not remain stuck in Loading or suppress a reload.
    assert!(!backend.state().first.is_loading());
    assert_eq!(backend.state().first.state(), ResourceState::Idle);
    assert!(!backend.state_mut().first.cancel());

    // Calling load(1) again on first must start a new fetch and succeed.
    backend.dispatch(SharedTaskKeyMsg::LoadFirst).unwrap();
    wait_for(&mut backend, "first resource reloaded", |s| {
        s.first.is_ready()
    });
    assert_eq!(
        backend.state().first.value().map(String::as_str),
        Some("first-1-v2")
    );
}

#[test]
fn cancel_clear_drop_and_cross_instance_isolation() {
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Arc::new(Mutex::new(release_rx));
    let cancelled = Arc::new(AtomicBool::new(false));

    let fetcher: FetchFn = {
        let cancelled = Arc::clone(&cancelled);
        Arc::new(move |key, cancel| {
            if *key == 1 || *key == 4 {
                let _ = started_tx.send(());
                let _ = release_rx.lock().unwrap().recv_timeout(TIMEOUT);
                if cancel.is_cancelled() {
                    cancelled.store(true, Ordering::Release);
                }
            }
            Ok(NonCloneValue {
                key: *key,
                revision: 1,
            })
        })
    };

    let mut backend = TestBackend::new(Harness::new(4, fetcher));
    backend.dispatch(HarnessMsg::Load(1)).unwrap();
    started_rx
        .recv_timeout(TIMEOUT)
        .expect("fetch should start");

    backend.dispatch(HarnessMsg::Cancel).unwrap();
    assert_eq!(backend.state().resource.state(), ResourceState::Idle);
    assert_eq!(backend.state().resource.key(), Some(&1));
    release_tx.send(()).unwrap();

    let deadline = Instant::now() + TIMEOUT;
    while !cancelled.load(Ordering::Acquire) {
        assert!(Instant::now() < deadline, "cancel token was never observed");
        std::thread::sleep(Duration::from_millis(1));
    }

    // Load key 2, hold its event, and verify a foreign Resource rejects it.
    backend.state_mut().hold_events = true;
    backend.dispatch(HarnessMsg::Load(2)).unwrap();
    wait_for(&mut backend, "held event for key 2", |s| s.held.len() == 1);
    let foreign_event = backend.state_mut().held.remove(0);
    let mut other: Resource<u32, NonCloneValue, String> = Resource::new();
    assert!(!other.apply(foreign_event));

    // Clear resets active key and cache.
    backend.state_mut().hold_events = false;
    backend.dispatch(HarnessMsg::Load(3)).unwrap();
    wait_for(&mut backend, "key 3 ready", |s| s.resource.is_ready());
    backend.dispatch(HarnessMsg::Clear).unwrap();
    assert_eq!(backend.state().resource.state(), ResourceState::Idle);
    assert_eq!(backend.state().resource.key(), None);
    assert_eq!(backend.state().resource.cached_len(), 0);

    // Dropping the backend (and its Resource) cancels an in-flight load cooperatively.
    cancelled.store(false, Ordering::Release);
    backend.dispatch(HarnessMsg::Load(4)).unwrap();
    started_rx
        .recv_timeout(TIMEOUT)
        .expect("key 4 fetch should start");
    drop(backend);
    release_tx.send(()).unwrap();

    let deadline = Instant::now() + TIMEOUT;
    while !cancelled.load(Ordering::Acquire) {
        assert!(
            Instant::now() < deadline,
            "drop cancel token was never observed"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn dropped_resource_queued_event_and_sibling_resource_events_are_rejected_by_token_identity() {
    struct SwapComponent {
        second_started: mpsc::Sender<()>,
        second_release: Arc<Mutex<mpsc::Receiver<()>>>,
    }

    struct SwapState {
        primary: Resource<u32, NonCloneValue, String>,
        sibling: Resource<u32, NonCloneValue, String>,
        held_primary: Vec<ResourceEvent<u32, NonCloneValue, String>>,
        held_sibling: Vec<ResourceEvent<u32, NonCloneValue, String>>,
        hold_events: bool,
    }

    enum SwapMsg {
        StartPrimaryFirst,
        ReplacePrimaryAndStartGated,
        StartSiblingFirst,
        PrimaryEvent(ResourceEvent<u32, NonCloneValue, String>),
        SiblingEvent(ResourceEvent<u32, NonCloneValue, String>),
    }

    impl Component for SwapComponent {
        type Properties = ();
        type State = SwapState;
        type Message = SwapMsg;

        fn create_state(&self, _props: &()) -> SwapState {
            SwapState {
                primary: Resource::new().task_key("shared-key"),
                sibling: Resource::new().task_key("sibling-key"),
                held_primary: Vec::new(),
                held_sibling: Vec::new(),
                hold_events: true,
            }
        }

        fn update(&mut self, msg: SwapMsg, ctx: &mut Context<Self>) -> Update {
            let link = ctx.link().clone();
            match msg {
                SwapMsg::StartPrimaryFirst => {
                    let cmd =
                        ctx.state
                            .primary
                            .load(1, &link, SwapMsg::PrimaryEvent, |key, _cancel| {
                                Ok(NonCloneValue {
                                    key: *key,
                                    revision: 100,
                                })
                            });
                    Update::render_with_command(cmd)
                }
                SwapMsg::ReplacePrimaryAndStartGated => {
                    // Drop the old Resource and replace it with a brand-new Resource using the
                    // same task key and starting its very first load for the exact same key (1).
                    ctx.state.primary = Resource::new().task_key("shared-key");
                    let started = self.second_started.clone();
                    let release = Arc::clone(&self.second_release);
                    let cmd = ctx.state.primary.load(
                        1,
                        &link,
                        SwapMsg::PrimaryEvent,
                        move |key, _cancel| {
                            let _ = started.send(());
                            let _ = release.lock().unwrap().recv_timeout(TIMEOUT);
                            Ok(NonCloneValue {
                                key: *key,
                                revision: 200,
                            })
                        },
                    );
                    Update::render_with_command(cmd)
                }
                SwapMsg::StartSiblingFirst => {
                    let cmd =
                        ctx.state
                            .sibling
                            .load(1, &link, SwapMsg::SiblingEvent, |key, _cancel| {
                                Ok(NonCloneValue {
                                    key: *key,
                                    revision: 300,
                                })
                            });
                    Update::render_with_command(cmd)
                }
                SwapMsg::PrimaryEvent(event) => {
                    if ctx.state.hold_events {
                        ctx.state.held_primary.push(event);
                        Update::none()
                    } else if ctx.state.primary.apply(event) {
                        Update::render()
                    } else {
                        Update::none()
                    }
                }
                SwapMsg::SiblingEvent(event) => {
                    if ctx.state.hold_events {
                        ctx.state.held_sibling.push(event);
                        Update::none()
                    } else if ctx.state.sibling.apply(event) {
                        Update::render()
                    } else {
                        Update::none()
                    }
                }
            }
        }

        fn view(&self, _ctx: &Context<Self>) -> Element {
            Text::new("swap").into()
        }
    }

    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let mut backend = TestBackend::new(SwapComponent {
        second_started: started_tx,
        second_release: Arc::new(Mutex::new(release_rx)),
    });

    // Queue a completion from the first Resource for key 1 (first request).
    backend.dispatch(SwapMsg::StartPrimaryFirst).unwrap();
    wait_for(&mut backend, "held first primary event", |s| {
        s.held_primary.len() == 1
    });
    let dropped_resource_event = backend.state_mut().held_primary.remove(0);

    // Queue a completion from a sibling Resource for the exact same key 1 (first request).
    backend.dispatch(SwapMsg::StartSiblingFirst).unwrap();
    wait_for(&mut backend, "held sibling event", |s| {
        s.held_sibling.len() == 1
    });
    let sibling_event = backend.state_mut().held_sibling.remove(0);

    // Drop the old primary Resource and start a brand-new Resource's first request for key 1.
    backend.state_mut().hold_events = false;
    backend
        .dispatch(SwapMsg::ReplacePrimaryAndStartGated)
        .unwrap();
    started_rx
        .recv_timeout(TIMEOUT)
        .expect("replacement resource fetch should start");
    assert!(backend.state().primary.is_loading());

    // Neither the dropped Resource's queued event nor the sibling Resource's event may be accepted.
    assert!(
        !backend.state_mut().primary.apply(dropped_resource_event),
        "queued completion from dropped Resource must not be accepted by a new Resource"
    );
    assert!(
        !backend.state_mut().primary.apply(sibling_event),
        "completion from sibling Resource must not be accepted"
    );
    assert!(backend.state().primary.is_loading());

    // Releasing the replacement Resource's own request commits revision 200.
    release_tx.send(()).unwrap();
    wait_for(&mut backend, "replacement primary ready", |s| {
        s.primary.is_ready()
    });
    assert_eq!(
        backend.state().primary.value(),
        Some(&NonCloneValue {
            key: 1,
            revision: 200
        })
    );
}

#[test]
fn separate_resources_on_same_component_do_not_cancel_each_other() {
    struct DualComponent;

    #[derive(Default)]
    struct DualState {
        left: Resource<u32, String, ()>,
        right: Resource<u32, String, ()>,
    }

    enum DualMsg {
        StartBoth,
        Left(ResourceEvent<u32, String, ()>),
        Right(ResourceEvent<u32, String, ()>),
    }

    impl Component for DualComponent {
        type Properties = ();
        type State = DualState;
        type Message = DualMsg;

        fn create_state(&self, _props: &()) -> DualState {
            DualState::default()
        }

        fn update(&mut self, msg: DualMsg, ctx: &mut Context<Self>) -> Update {
            let link = ctx.link().clone();
            match msg {
                DualMsg::StartBoth => {
                    let left = ctx.state.left.load(1, &link, DualMsg::Left, |k, cancel| {
                        std::thread::sleep(Duration::from_millis(15));
                        assert!(!cancel.is_cancelled());
                        Ok(format!("left-{k}"))
                    });
                    let right = ctx.state.right.load(2, &link, DualMsg::Right, |k, cancel| {
                        std::thread::sleep(Duration::from_millis(15));
                        assert!(!cancel.is_cancelled());
                        Ok(format!("right-{k}"))
                    });
                    Update::render_with_command(left).merge(Update::render_with_command(right))
                }
                DualMsg::Left(event) => {
                    ctx.state.left.apply(event);
                    Update::render()
                }
                DualMsg::Right(event) => {
                    ctx.state.right.apply(event);
                    Update::render()
                }
            }
        }

        fn view(&self, _ctx: &Context<Self>) -> Element {
            Text::new("dual").into()
        }
    }

    let mut backend = TestBackend::new(DualComponent);
    backend.dispatch(DualMsg::StartBoth).unwrap();
    wait_for(&mut backend, "both resources ready", |s| {
        s.left.is_ready() && s.right.is_ready()
    });
    assert_eq!(
        backend.state().left.value().map(String::as_str),
        Some("left-1")
    );
    assert_eq!(
        backend.state().right.value().map(String::as_str),
        Some("right-2")
    );
}

#[test]
fn load_with_tracks_detached_busy_work_for_automation_idle() {
    struct Detached {
        release: Arc<Mutex<Option<mpsc::Receiver<()>>>>,
    }

    #[derive(Default)]
    struct DetachedState {
        item: Resource<u32, String, String>,
    }

    enum DetachedMsg {
        Loaded(ResourceEvent<u32, String, String>),
    }

    impl Component for Detached {
        type Properties = ();
        type State = DetachedState;
        type Message = DetachedMsg;

        fn create_state(&self, _props: &()) -> DetachedState {
            DetachedState::default()
        }

        fn init(&mut self, ctx: &mut Context<Self>) -> Update {
            let rx = self.release.lock().unwrap().take().unwrap();
            let link = ctx.link().clone();
            let cmd = ctx.state.item.load_with(
                7,
                &link,
                DetachedMsg::Loaded,
                move |task: ResourceTask<_, _, _, _>| {
                    let busy = task.busy();
                    std::thread::spawn(move || {
                        let _busy = busy;
                        let _ = rx.recv_timeout(TIMEOUT);
                        let key = *task.key();
                        let _ = task.finish(Ok(format!("detached-{key}")));
                    });
                },
            );
            Update::render_with_command(cmd)
        }

        fn update(&mut self, msg: DetachedMsg, ctx: &mut Context<Self>) -> Update {
            match msg {
                DetachedMsg::Loaded(event) => {
                    if ctx.state.item.apply(event) {
                        Update::render()
                    } else {
                        Update::none()
                    }
                }
            }
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            match ctx.state.item.state() {
                ResourceState::Ready(text) => Text::new(text.as_str()).into(),
                _ => Text::new("loading").into(),
            }
        }
    }

    let (tx, rx) = mpsc::channel();
    let mut session = AutomationSession::new(
        Detached {
            release: Arc::new(Mutex::new(Some(rx))),
        },
        AutomationOptions::default(),
    )
    .unwrap();

    // Release detached thread; wait_for_idle must wait until BusyGuard drops and message applies.
    tx.send(()).unwrap();
    session
        .wait_for_idle(TIMEOUT, Duration::from_millis(20))
        .unwrap();
    session
        .wait_for(
            WaitCondition::Exists(Selector::text_contains("detached-7")),
            TIMEOUT,
        )
        .unwrap();
}

#[test]
fn async_resource_example_flows_through_cache_retry_refresh_and_invalidate() {
    let mut backend = TestBackend::new_with_viewport(
        recipe::ServiceInspector {
            backend: recipe::SimulatedBackend::new(Duration::ZERO),
        },
        Rect {
            x: 0,
            y: 0,
            w: 110,
            h: 24,
        },
    );

    // Initial service ("auth") loads automatically.
    wait_for_text(&mut backend, "Healthy snapshot #1 for `auth`.");
    assert_eq!(backend.state().report.cached_len(), 1);

    // Select "billing" -> fails first load, then 't' explicitly retries and recovers.
    backend.dispatch(recipe::Msg::Select(1)).unwrap();
    wait_for_text(&mut backend, "503 upstream ledger timeout");
    assert!(backend.state().report.is_error());

    backend.send_key(key(KeyCode::Char('t'))).unwrap();
    wait_for_text(&mut backend, "Healthy snapshot #3 for `billing`.");
    assert!(backend.state().report.is_ready());
    assert_eq!(backend.state().report.cached_len(), 2);

    // Refresh updates revision while keeping the view alive.
    let prev_rev = backend.state().report.value().unwrap().revision;
    backend.send_key(key(KeyCode::Char('r'))).unwrap();
    wait_for(&mut backend, "billing refreshed", |s| {
        s.report.is_ready() && s.report.value().is_some_and(|r| r.revision > prev_rev)
    });

    // Invalidate marks active key stale and removes it from cache.
    backend.send_key(key(KeyCode::Char('i'))).unwrap();
    assert!(backend.state().report.is_stale());
    assert!(
        backend
            .capture_frame()
            .plain_text()
            .contains("Snapshot marked stale")
    );
}
