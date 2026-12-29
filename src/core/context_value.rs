//! Typed context values and the provider chain shared by retained views.

use std::any::{Any, TypeId};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

/// Values that can be provided through `ContextProvider<T>` and consumed via
/// `Context::use_context` or `Context::select_context`.
pub trait ContextValue: Clone + PartialEq + 'static {}

impl<T> ContextValue for T where T: Clone + PartialEq + 'static {}

// Each component has a stable link, even when it has no providers yet. A
// retained grandchild follows that link through ancestor moves and scoped
// refreshes. Each provider owns just its value, never a copy of the subtree.
#[derive(Clone, Default)]
pub(crate) struct ContextScope(Option<Rc<RefCell<Layer>>>);

struct Layer {
    parent: ContextScope,
    provided: Option<Provided>,
}

#[derive(Clone)]
pub(crate) struct Provided {
    value: Arc<dyn Any>,
    generation: u64,
}

impl Provided {
    pub(crate) fn get<T: ContextValue>(&self) -> Option<&T> {
        self.value.downcast_ref()
    }
}

impl ContextScope {
    pub(crate) fn child(&self) -> Self {
        Self(Some(Rc::new(RefCell::new(Layer {
            parent: self.clone(),
            provided: None,
        }))))
    }

    pub(crate) fn reparent(&self, parent: &Self) {
        if let Some(layer) = &self.0 {
            layer.borrow_mut().parent = parent.clone();
        }
    }

    pub(crate) fn provide(
        &self,
        previous: Option<&Self>,
        value: Arc<dyn Any>,
        equals: fn(&dyn Any, &dyn Any) -> bool,
        counter: &mut u64,
    ) -> Self {
        let scope = previous.cloned().unwrap_or_else(|| self.child());
        if let Some(layer) = &scope.0 {
            let old = layer.borrow().provided.clone();
            let generation = match old {
                Some(old) if equals(&*old.value, &*value) => old.generation,
                _ => {
                    *counter = counter.wrapping_add(1).max(1);
                    *counter
                }
            };
            *layer.borrow_mut() = Layer {
                parent: self.clone(),
                provided: Some(Provided { value, generation }),
            };
        }
        scope
    }

    pub(crate) fn lookup(&self, id: TypeId) -> Option<Provided> {
        let mut current = self.clone();
        while let Some(layer) = current.0 {
            let layer = layer.borrow();
            if let Some(provider) = &layer.provided
                && provider.value.as_ref().type_id() == id
            {
                return Some(provider.clone());
            }
            current = layer.parent.clone();
        }
        None
    }
}

type MatchesSelection = Box<dyn Fn(&Provided) -> bool>;

pub(crate) struct ContextRead {
    type_id: TypeId,
    #[cfg(feature = "devtools")]
    pub(crate) name: &'static str,
    generation: Cell<u64>,
    matches_selection: Option<MatchesSelection>,
}

impl ContextRead {
    pub(crate) fn reads_whole<T: ContextValue>(&self) -> bool {
        self.type_id == TypeId::of::<T>() && self.matches_selection.is_none()
    }

    pub(crate) fn whole<T: ContextValue>(provider: Option<&Provided>) -> Self {
        Self {
            type_id: TypeId::of::<T>(),
            #[cfg(feature = "devtools")]
            name: std::any::type_name::<T>(),
            generation: Cell::new(provider.map_or(0, |p| p.generation)),
            matches_selection: None,
        }
    }

    pub(crate) fn selected<T: ContextValue, S: PartialEq + 'static>(
        provider: Option<&Provided>,
        project: impl Fn(&T) -> S + 'static,
        selected: Option<S>,
    ) -> Self {
        let mut read = Self::whole::<T>(provider);
        // Missing and present are distinct even if the selected value is itself None.
        if let Some(selected) = selected {
            read.matches_selection = Some(Box::new(move |next| {
                next.get::<T>()
                    .is_some_and(|value| project(value) == selected)
            }));
        }
        read
    }

    pub(crate) fn matches(&self, scope: &ContextScope) -> bool {
        let next = scope.lookup(self.type_id);
        let generation = next.as_ref().map_or(0, |p| p.generation);
        if self.generation.get() == generation {
            return true;
        }
        if let (Some(matches), Some(next)) = (&self.matches_selection, next)
            && matches(&next)
        {
            // An unrelated field changed. Later retain checks for this same
            // provider generation can now skip the projection.
            self.generation.set(generation);
            return true;
        }
        false
    }
}
