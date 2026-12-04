use std::cell::RefCell;

use crate::core::element::Key;

thread_local! {
    static DRAG_SOURCE_SNAPSHOT_COLLAPSE_KEY: RefCell<Option<Key>> = const { RefCell::new(None) };
}

#[cfg(test)]
pub(crate) fn set_drag_source_snapshot_collapse_key(key: Option<Key>) {
    DRAG_SOURCE_SNAPSHOT_COLLAPSE_KEY.with(|c| *c.borrow_mut() = key);
}

pub(crate) struct DragSourceLayoutScope(Option<Key>);

impl DragSourceLayoutScope {
    pub(crate) fn enter(key: Option<Key>) -> Self {
        Self(DRAG_SOURCE_SNAPSHOT_COLLAPSE_KEY.replace(key))
    }
}

impl Drop for DragSourceLayoutScope {
    fn drop(&mut self) {
        DRAG_SOURCE_SNAPSHOT_COLLAPSE_KEY.replace(self.0.take());
    }
}

pub(crate) fn drag_source_snapshot_collapse_key() -> Option<Key> {
    DRAG_SOURCE_SNAPSHOT_COLLAPSE_KEY.with(|c| c.borrow().clone())
}
