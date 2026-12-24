//! One handoff between builds. Scope IDs, arena indices and TypeIds belong to
//! a single process, so only type names and logical keys cross this boundary.
use std::collections::BTreeMap;

use base64::{Engine as _, engine::general_purpose::STANDARD_NO_PAD};
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Arena, ComponentEntry, ComponentId, ComponentRegistry, PathSegment, Rect};
use crate::{Component, Context};

type Entries = Arena<ComponentEntry, ComponentId>;

#[derive(Default, Serialize, Deserialize)]
struct Saved {
    root_type: String,
    root: Option<String>,
    children: BTreeMap<String, String>,
}

pub(crate) struct Reload {
    pending: Saved,
    // Only allocated in a supervised session. HostState's previous slots can
    // disappear on a memo hit even while the child remains mounted.
    paths: FxHashMap<ComponentId, Box<[PathSegment]>>,
}

pub(super) fn restore<C: Component>(component: &mut C, ctx: &mut Context<C>, bytes: &[u8]) {
    if !component.restore_reload_state(ctx, bytes) {
        ctx.state = component.create_state(&ctx.props);
    }
}

impl ComponentRegistry {
    pub(crate) fn save_reload_state(&self, root_type: &str, root: Option<Vec<u8>>) -> Value {
        let mut children = BTreeMap::new();
        if let Some(reload) = &self.reload {
            for entry in self.arena.iter_active() {
                if let Some(key) = reload.key(&self.arena, entry.id)
                    && let Some(bytes) = entry.component.save_reload_state()
                {
                    children.insert(key, STANDARD_NO_PAD.encode(bytes));
                }
            }
        }
        serde_json::to_value(Saved {
            root_type: root_type.to_owned(),
            root: root.map(|bytes| STANDARD_NO_PAD.encode(bytes)),
            children,
        })
        .unwrap_or_default()
    }

    pub(crate) fn start_reload_session(&mut self, value: Value, name: &str) {
        let pending = serde_json::from_value::<Saved>(value)
            .ok()
            .filter(|s| s.root_type == name)
            .unwrap_or_default();
        self.reload = Some(Box::new(Reload {
            pending,
            paths: FxHashMap::default(),
        }));
    }
}

impl Reload {
    fn key(&self, entries: &Entries, mut id: ComponentId) -> Option<String> {
        // State keys are global. Ordinary keys require a matching container
        // path and keyed ancestry. Debug quotes key strings and preserves
        // segment tags. Changes to path representation invalidate the key.
        let mut segments = Vec::new();
        loop {
            let entry = entries.get(id);
            if let Some(key) = &entry.state_key {
                segments.push((entry.full_name, key, None));
                break;
            }
            segments.push((
                entry.full_name,
                entry.key.as_ref()?,
                Some(self.paths.get(&id)?),
            ));
            let Some(parent) = entry.parent else {
                break;
            };
            id = parent;
        }
        Some(format!("{segments:?}"))
    }

    pub(crate) fn restore_root<C: Component>(&mut self, component: &mut C, ctx: &mut Context<C>) {
        if let Some(bytes) = self
            .pending
            .root
            .take()
            .and_then(|s| STANDARD_NO_PAD.decode(s).ok())
        {
            restore(component, ctx, &bytes);
        }
    }

    pub(super) fn mount(
        &mut self,
        entries: &mut Entries,
        id: ComponentId,
        path: &[PathSegment],
        viewport: Rect,
    ) {
        let entry = entries.get(id);
        if entry.state_key.is_none() && entry.key.is_some() {
            self.paths.entry(id).or_insert_with(|| path.into());
        } else {
            self.paths.remove(&id);
        }
        if !entry.initialized
            && !self.pending.children.is_empty()
            && let Some(key) = self.key(entries, id)
            && let Some(encoded) = self.pending.children.remove(&key)
            && let Ok(bytes) = STANDARD_NO_PAD.decode(encoded)
        {
            let entry = entries.get_mut(id);
            entry.component.set_viewport(viewport);
            entry.component.restore_reload_state(&bytes);
        }
    }

    pub(crate) fn finish_first_view(&mut self) {
        self.pending.children.clear();
    }

    pub(super) fn unmount(&mut self, id: ComponentId) {
        self.paths.remove(&id);
    }
}
