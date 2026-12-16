//! Named insertion points for application extensions.

use crate::Element;
use std::rc::Rc;
use std::sync::Arc;

type Factory<C> = Rc<dyn Fn(&C) -> Option<Element>>;

struct Contribution<C> {
    plugin: Arc<str>,
    slot: Arc<str>,
    order: i32,
    render: Factory<C>,
}

/// Application-owned insertion points for trusted extensions.
///
/// Each plugin contributes at most one element per slot. Render callbacks run
/// synchronously on the UI thread, with only the context the host provides.
/// Mutate the registry in an update and request a render to apply changes.
///
/// ```
/// use tui_lipan::{SlotRegistry, Text};
/// let mut slots = SlotRegistry::<usize>::new();
/// slots.register("status", "errors", 10, |count| {
///     (*count != 0).then(|| Text::new(format!("{count} errors")).into())
/// });
/// assert!(slots.render("status", &0).is_empty());
/// assert_eq!(slots.render("status", &3).len(), 1);
/// ```
pub struct SlotRegistry<C> {
    entries: Vec<Contribution<C>>,
}

impl<C> Default for SlotRegistry<C> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
        }
    }
}

impl<C> SlotRegistry<C> {
    /// Create an empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Add or replace this plugin's contribution in the named slot. Returns
    /// true on replacement. Lower orders appear first, with registration
    /// order breaking ties. Return `None` to hide the contribution this frame.
    pub fn register(
        &mut self,
        slot: impl Into<Arc<str>>,
        plugin: impl Into<Arc<str>>,
        order: i32,
        render: impl Fn(&C) -> Option<Element> + 'static,
    ) -> bool {
        let slot = slot.into();
        let plugin = plugin.into();
        let entry = Contribution {
            slot,
            plugin,
            order,
            render: Rc::new(render),
        };
        let existing = self
            .entries
            .iter_mut()
            .find(|e| e.slot == entry.slot && e.plugin == entry.plugin);
        let replaced = existing.is_some();
        if let Some(old) = existing {
            *old = entry;
        } else {
            self.entries.push(entry);
        }
        replaced
    }

    /// Unload all contributions of one plugin. Returns the number removed.
    pub fn remove(&mut self, plugin: &str) -> usize {
        let before = self.entries.len();
        self.entries.retain(|entry| &*entry.plugin != plugin);
        before - self.entries.len()
    }

    /// Build the visible children for this slot, in display order. Explicit
    /// keys are preserved. Other elements get a key scoped by slot and plugin.
    pub fn render(&self, slot: &str, context: &C) -> Vec<Element> {
        let mut entries: Vec<_> = self.entries.iter().filter(|e| &*e.slot == slot).collect();
        entries.sort_by_key(|e| e.order);
        entries
            .into_iter()
            .filter_map(|entry| {
                let child = (entry.render)(context)?;
                Some(if child.key.is_some() {
                    child
                } else {
                    child.key(format!("slot:{}:{slot}:{}", slot.len(), entry.plugin))
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Key, Text};

    #[test]
    fn replacement_and_unload_preserve_sibling_order_and_explicit_keys() {
        let mut slots = SlotRegistry::<bool>::new();
        for (slot, plugin, order) in [
            ("bar", "a", 5),
            ("bar", "b", 5),
            ("menu", "a", 0),
            ("bar", "c", 2),
        ] {
            slots.register(slot, plugin, order, move |_| {
                Some(Element::from(Text::new(plugin)).key(plugin))
            });
        }
        assert!(slots.register("bar", "a", 5, |active| {
            active.then(|| Element::from(Text::new("new")).key("new"))
        }));
        let keys = |items: Vec<Element>| {
            items
                .into_iter()
                .map(|e| e.key.unwrap())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            keys(slots.render("bar", &true)),
            [Key::from("c"), Key::from("new"), Key::from("b")]
        );
        assert_eq!(
            keys(slots.render("bar", &false)),
            [Key::from("c"), Key::from("b")]
        );
        assert_eq!(slots.remove("a"), 2);
        assert!(slots.render("menu", &true).is_empty());
    }
}
