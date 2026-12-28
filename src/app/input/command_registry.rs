//! Runtime command registry used by command palette style UIs.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fmt;
use std::rc::Rc;
use std::sync::Arc;

use crate::app::input::key_dispatch::CommandConflictPolicy;
use crate::app::input::keymap::{Action, Keymap};
use crate::callback::Callback;
use crate::callback::ScopeId;
use crate::core::event::KeyEvent;
use crate::input::{ChordMatcher, ChordResult, KeyBinding, KeyBindings, KeyStep};

/// Stable identifier for a registered command.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct CommandId(Arc<str>);

impl CommandId {
    /// Borrow this id as `&str`.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&str> for CommandId {
    fn from(value: &str) -> Self {
        Self(Arc::from(value))
    }
}

impl From<String> for CommandId {
    fn from(value: String) -> Self {
        Self(Arc::from(value))
    }
}

impl From<Arc<str>> for CommandId {
    fn from(value: Arc<str>) -> Self {
        Self(value)
    }
}

impl fmt::Display for CommandId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One command entry in the runtime registry.
#[derive(Clone)]
pub struct CommandEntry {
    /// Stable command id.
    pub id: CommandId,
    /// Label shown in command palettes.
    pub label: Arc<str>,
    /// Optional longer description.
    pub description: Option<Arc<str>>,
    /// Optional category/group label.
    pub category: Option<Arc<str>>,
    /// Optional keybinding hint shown on the right.
    pub keybinding_hint: Option<Arc<str>>,
    /// Executable keyboard and mouse shortcuts for this command.
    pub shortcuts: KeyBindings,
    /// Relative priority when resolving shortcut conflicts.
    pub priority: i32,
    /// Whether this command is currently actionable.
    pub enabled: bool,
    /// Whether a held shortcut runs the command again on each key auto-repeat.
    pub repeatable: bool,
    pub(crate) scope: Option<ScopeId>,
    /// Assigned by [`CommandRegistry::register`]; kept across compatible in-place replacements.
    pub(crate) registration: u64,
    /// Callback executed when command is run.
    pub handler: Callback<()>,
}

impl fmt::Debug for CommandEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CommandEntry")
            .field("id", &self.id)
            .field("label", &self.label)
            .field("description", &self.description)
            .field("category", &self.category)
            .field("keybinding_hint", &self.keybinding_hint)
            .field("shortcuts", &self.shortcuts)
            .field("priority", &self.priority)
            .field("enabled", &self.enabled)
            .field("repeatable", &self.repeatable)
            .field("scope", &self.scope)
            .finish()
    }
}

impl CommandEntry {
    /// Create a command entry builder.
    pub fn builder(id: impl Into<CommandId>) -> CommandBuilder {
        CommandBuilder::new(id)
    }

    fn same_binding(&self, other: &Self) -> bool {
        self.shortcuts == other.shortcuts
            && self.scope == other.scope
            && self.repeatable == other.repeatable
    }
}

/// Builder for [`CommandEntry`].
#[derive(Clone)]
pub struct CommandBuilder {
    id: CommandId,
    label: Arc<str>,
    description: Option<Arc<str>>,
    category: Option<Arc<str>>,
    keybinding_hint: Option<Arc<str>>,
    shortcut_bindings: Vec<KeyBinding>,
    priority: i32,
    enabled: bool,
    repeatable: bool,
    scope: Option<ScopeId>,
    handler: Callback<()>,
}

impl CommandBuilder {
    /// Create a builder with required id.
    pub fn new(id: impl Into<CommandId>) -> Self {
        Self {
            id: id.into(),
            label: Arc::from(""),
            description: None,
            category: None,
            keybinding_hint: None,
            shortcut_bindings: Vec::new(),
            priority: 0,
            enabled: true,
            repeatable: true,
            scope: None,
            handler: Callback::new(|_| {}),
        }
    }

    /// Set command label.
    pub fn label(mut self, label: impl Into<Arc<str>>) -> Self {
        self.label = label.into();
        self
    }

    /// Set optional description.
    pub fn description(mut self, description: impl Into<Arc<str>>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// Set optional category.
    pub fn category(mut self, category: impl Into<Arc<str>>) -> Self {
        self.category = Some(category.into());
        self
    }

    /// Set optional keybinding hint text for display only.
    pub fn keybinding_hint(mut self, hint: impl Into<Arc<str>>) -> Self {
        self.keybinding_hint = Some(hint.into());
        self
    }

    /// Set optional keybinding hint text directly.
    pub fn keybinding_hint_opt(mut self, hint: Option<Arc<str>>) -> Self {
        self.keybinding_hint = hint;
        self
    }

    /// Set keybinding hint derived from the configured keymap for an action.
    pub fn keybinding_from_keymap(mut self, keymap: &Keymap, action: Action) -> Self {
        self.keybinding_hint = keymap
            .binding_for_action(action)
            .map(|binding| Arc::<str>::from(binding.label()));
        self
    }

    /// Add an executable shortcut.
    ///
    /// Besides keys, a shortcut can name the wheel and the middle, side and extra mouse buttons,
    /// as in `alt-wheelup` or `mouseback`. Bound mouse input runs the command wherever the pointer
    /// is, before widgets and terminal programs see it. Each notch of the wheel runs it once.
    pub fn shortcut(mut self, binding: KeyBinding) -> Self {
        self.shortcut_bindings.push(binding);
        self
    }

    /// Add multiple executable shortcuts.
    pub fn shortcuts(mut self, bindings: KeyBindings) -> Self {
        self.shortcut_bindings.extend(bindings.iter().cloned());
        self
    }

    /// Set relative shortcut conflict priority.
    pub fn priority(mut self, priority: i32) -> Self {
        self.priority = priority;
        self
    }

    /// Set initial enabled state.
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Set whether holding a shortcut runs the command again on each key auto-repeat (default
    /// `true`).
    ///
    /// A non-repeatable command runs once per press: auto-repeats of its shortcut are consumed
    /// without running it. Commands that step through a list, such as moving focus, read better
    /// this way, while commands that grow or scroll something usually want to repeat. Holding the
    /// last key of a chord repeats the command it completed in the same way. A terminal
    /// reports repeats only when it speaks the Kitty keyboard protocol; elsewhere each repeat
    /// arrives as a fresh press and runs the command.
    pub fn repeatable(mut self, repeatable: bool) -> Self {
        self.repeatable = repeatable;
        self
    }

    /// Set command handler callback.
    pub fn handler(mut self, handler: Callback<()>) -> Self {
        self.handler = handler;
        self
    }

    /// Build the final command entry.
    pub fn build(self) -> CommandEntry {
        CommandEntry {
            id: self.id,
            label: self.label,
            description: self.description,
            category: self.category,
            keybinding_hint: self.keybinding_hint,
            shortcuts: KeyBindings::from_bindings(self.shortcut_bindings),
            priority: self.priority,
            enabled: self.enabled,
            repeatable: self.repeatable,
            scope: self.scope,
            registration: 0,
            handler: self.handler,
        }
    }
}

type ShortcutHints = HashMap<CommandId, Arc<str>>;

/// Shared runtime command registry.
#[derive(Clone, Default)]
pub struct CommandRegistry {
    entries: Rc<RefCell<HashMap<CommandId, CommandEntry>>>,
    order: Rc<RefCell<Vec<CommandId>>>,
    generation: Rc<Cell<u64>>,
    registrations: Rc<Cell<u64>>,
    conflict_policy: Rc<Cell<CommandConflictPolicy>>,
    hints: Rc<RefCell<Option<ShortcutHints>>>,
}

impl CommandRegistry {
    /// Create an empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    pub(crate) fn set_conflict_policy(&self, policy: CommandConflictPolicy) {
        if self.conflict_policy.replace(policy) != policy {
            self.hints.borrow_mut().take();
        }
    }

    /// Register a command (replaces same id while preserving registration order).
    pub fn register(&self, mut entry: CommandEntry) {
        let id = entry.id.clone();
        let mut entries = self.entries.borrow_mut();
        let mut order = self.order.borrow_mut();
        let previous = entries.get(&id);
        let replacing = previous.is_some();
        // Re-registering the same shortcuts with a fresh handler, as apps that rebuild their
        // commands do, keeps the registration a held key's repeats belong to.
        entry.registration = match previous {
            Some(previous) if previous.same_binding(&entry) => previous.registration,
            _ => {
                let next = self.registrations.get() + 1;
                self.registrations.set(next);
                next
            }
        };
        entries.insert(id.clone(), entry);
        if !replacing {
            order.push(id);
        }
        drop(entries);
        drop(order);
        self.bump_generation();
    }

    pub(crate) fn register_for_scope(&self, scope: ScopeId, entry: CommandEntry) {
        self.register(CommandEntry {
            scope: Some(scope),
            ..entry
        });
    }

    /// Remove a command by id.
    pub fn unregister(&self, id: impl Into<CommandId>) -> Option<CommandEntry> {
        let id = id.into();
        let removed = self.entries.borrow_mut().remove(&id);
        if removed.is_some() {
            self.order.borrow_mut().retain(|existing| existing != &id);
            self.bump_generation();
        }
        removed
    }

    /// Enable/disable a registered command.
    pub fn set_enabled(&self, id: impl Into<CommandId>, enabled: bool) -> bool {
        let id = id.into();
        let mut entries = self.entries.borrow_mut();
        let Some(entry) = entries.get_mut(&id) else {
            return false;
        };
        if entry.enabled != enabled {
            entry.enabled = enabled;
            self.bump_generation();
        }
        true
    }

    /// Execute a command by id when present and enabled.
    pub fn execute(&self, id: impl Into<CommandId>) -> bool {
        let id = id.into();
        let to_run = {
            let entries = self.entries.borrow();
            let Some(entry) = entries.get(&id) else {
                return false;
            };
            if !entry.enabled {
                return false;
            }
            entry.handler.clone()
        };
        to_run.emit(());
        true
    }

    /// Run a command reached through `key`, its shortcut's last key, and return the registration
    /// that owns the key's auto-repeats. An auto-repeat of a non-repeatable command is spent
    /// without running it.
    pub(crate) fn run_shortcut(
        &self,
        id: CommandId,
        key: KeyEvent,
        repeat: bool,
    ) -> Option<HeldShortcut> {
        let held = self
            .entries
            .borrow()
            .get(&id)
            .map(|entry| HeldShortcut::of(entry, key));
        if !repeat || held.as_ref().is_some_and(|held| held.repeatable) {
            self.execute(id);
        }
        held
    }

    /// Run an auto-repeat of a held shortcut. It runs only while the registration that took the
    /// press is still there, unchanged, and repeatable; otherwise the repeat is spent.
    pub(crate) fn run_held_repeat(&self, held: &HeldShortcut) {
        let current = self
            .entries
            .borrow()
            .get(&held.id)
            .is_some_and(|entry| held.repeatable && entry.registration == held.registration);
        if current {
            self.execute(held.id.clone());
        }
    }

    /// Resolve enabled commands whose shortcuts match a single key event.
    pub fn matching_enabled_shortcuts(
        &self,
        key: KeyEvent,
        policy: CommandConflictPolicy,
    ) -> Vec<CommandId> {
        let entries = self.entries.borrow();
        let order = self.order.borrow();
        let mut matches = Vec::new();

        for id in order.iter() {
            let Some(entry) = entries.get(id) else {
                continue;
            };
            if !entry.enabled {
                continue;
            }
            if entry
                .shortcuts
                .iter()
                .any(|binding| binding.step_count() == 1 && binding.matches_sequence(&[key]))
            {
                matches.push(id.clone());
            }
        }

        resolve_shortcut_conflicts(matches, &entries, policy)
    }

    // Resolve competing single-key bindings once per generation, so presenting all
    // shortcuts and dispatching a key use the same matcher without a scan per key.
    // Complete chords retain ChordMatcher's first-registered precedence.
    fn shortcut_matcher(&self, policy: CommandConflictPolicy) -> ChordMatcher<CommandId> {
        let entries = self.entries.borrow();
        let order = self.order.borrow();
        let mut bindings = Vec::new();
        let mut singles = HashMap::<&KeyBinding, Vec<CommandId>>::new();
        for entry in order
            .iter()
            .filter_map(|id| entries.get(id))
            .filter(|entry| entry.enabled)
        {
            for binding in entry.shortcuts.iter() {
                if policy == CommandConflictPolicy::HighestPriority && !binding.is_chord() {
                    singles.entry(binding).or_default().push(entry.id.clone());
                } else {
                    bindings.push((binding, entry.id.clone()));
                }
            }
        }
        for (binding, candidates) in singles {
            if let Some(winner) = resolve_shortcut_conflicts(candidates, &entries, policy).pop() {
                bindings.push((binding, winner));
            }
        }
        ChordMatcher::from_bindings(bindings)
    }

    pub(crate) fn ordered_entries(&self) -> Vec<CommandEntry> {
        let entries = self.entries.borrow();
        self.order
            .borrow()
            .iter()
            .filter_map(|id| entries.get(id).cloned())
            .collect()
    }

    pub(crate) fn entry(&self, id: &CommandId) -> Option<CommandEntry> {
        self.entries.borrow().get(id).cloned()
    }

    /// Keep hints in sync with the same conflicts and chord prefixes that dispatch resolves.
    /// Presentation-only commands (including framework actions) keep their explicit hints.
    pub(crate) fn display_hint(&self, command: &CommandEntry) -> Option<Arc<str>> {
        if command.shortcuts.is_empty() {
            return command.keybinding_hint.clone();
        }
        let mut hints = self.hints.borrow_mut();
        let hints = hints.get_or_insert_with(|| {
            let mut matcher = self.shortcut_matcher(self.conflict_policy.get());
            let mut labels = HashMap::new();
            for entry in self.entries.borrow().values().filter(|entry| entry.enabled) {
                let active = entry
                    .shortcuts
                    .iter()
                    .filter(|binding| matcher.resolve_binding(binding) == Some(&entry.id));
                let bindings = KeyBindings::from_bindings(active.cloned());
                if !bindings.is_empty() {
                    labels.insert(entry.id.clone(), Arc::from(bindings.label()));
                }
            }
            labels
        });
        hints.get(&command.id).cloned()
    }

    /// Snapshot all registered entries.
    pub fn entries(&self) -> Vec<CommandEntry> {
        self.ordered_entries()
    }

    pub(crate) fn unregister_scope(&self, scope: ScopeId) {
        let before = self.entries.borrow().len();
        self.entries
            .borrow_mut()
            .retain(|_, entry| entry.scope != Some(scope));
        self.order
            .borrow_mut()
            .retain(|id| self.entries.borrow().contains_key(id));
        if self.entries.borrow().len() != before {
            self.bump_generation();
        }
    }

    /// Monotonic generation used by listeners to detect updates.
    pub fn generation(&self) -> u64 {
        self.generation.get()
    }

    fn bump_generation(&self) {
        self.hints.borrow_mut().take();
        self.generation
            .set(self.generation.get().wrapping_add(1).max(1));
    }
}

fn resolve_shortcut_conflicts(
    matches: Vec<CommandId>,
    entries: &HashMap<CommandId, CommandEntry>,
    policy: CommandConflictPolicy,
) -> Vec<CommandId> {
    if matches.len() <= 1 {
        return matches;
    }

    match policy {
        CommandConflictPolicy::FirstRegistered => vec![matches[0].clone()],
        CommandConflictPolicy::HighestPriority => {
            let winner = matches.into_iter().max_by(|left, right| {
                let left_priority = entries.get(left).map(|entry| entry.priority).unwrap_or(0);
                let right_priority = entries.get(right).map(|entry| entry.priority).unwrap_or(0);
                left_priority.cmp(&right_priority)
            });
            winner.into_iter().collect()
        }
    }
}

/// The command a shortcut ran, kept so the auto-repeats of the key that ran it stay with it.
///
/// It belongs to one registration. Re-registering the command with the same shortcuts, scope and
/// repeat setting keeps that registration, so an app may rebuild its commands with fresh handlers;
/// removing the command or replacing it with other shortcuts ends it for good.
#[derive(Clone, Debug)]
pub(crate) struct HeldShortcut {
    key: KeyEvent,
    id: CommandId,
    registration: u64,
    repeatable: bool,
}

impl HeldShortcut {
    fn of(entry: &CommandEntry, key: KeyEvent) -> Self {
        Self {
            key,
            id: entry.id.clone(),
            registration: entry.registration,
            repeatable: entry.repeatable,
        }
    }

    pub(crate) fn key(&self) -> KeyEvent {
        self.key
    }
}

/// Result of feeding a key into [`CommandShortcutRuntime`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum CommandShortcutResult {
    None,
    Pending,
    Matched(CommandId),
    Mismatch,
}

/// Stateful matcher for executable app command shortcuts.
pub(crate) struct CommandShortcutRuntime {
    matcher: ChordMatcher<CommandId>,
    registry_generation: u64,
    conflict_policy: CommandConflictPolicy,
    /// Whether a key started a chord since [`take_started`](Self::take_started) last ran.
    started: bool,
}

impl CommandShortcutRuntime {
    pub(crate) fn new(registry: &CommandRegistry, conflict_policy: CommandConflictPolicy) -> Self {
        Self {
            matcher: registry.shortcut_matcher(conflict_policy),
            registry_generation: registry.generation(),
            conflict_policy,
            started: false,
        }
    }

    /// Rebuild the matcher when the registry changed. A pending chord survives when the changed
    /// registry still continues every key typed so far, so an app that enables or disables
    /// commands between two keys of a chord does not cancel it. The replay never lets a typed key
    /// start an unrelated chord.
    pub(crate) fn sync_registry(&mut self, registry: &CommandRegistry) {
        let generation = registry.generation();
        if self.registry_generation == generation {
            return;
        }
        let mut matcher = registry.shortcut_matcher(self.conflict_policy);
        matcher.resume(&self.matcher);
        self.matcher = matcher;
        self.registry_generation = generation;
    }

    pub(crate) fn reset(&mut self) {
        self.matcher.reset();
    }

    pub(crate) fn feed(
        &mut self,
        key: KeyEvent,
        registry: &CommandRegistry,
    ) -> CommandShortcutResult {
        self.sync_registry(registry);
        let was_pending = self.matcher.is_pending();
        // A key that does not continue a pending chord is a mismatch, never the start of another
        // chord: the dispatcher applies the mismatch policy and offers it to widgets first.
        let fed = if was_pending {
            self.matcher.continue_chord(&key)
        } else {
            self.matcher.feed(&key)
        };
        if !was_pending && matches!(fed, ChordResult::Pending) {
            self.started = true;
        }
        match fed {
            ChordResult::None => {
                if was_pending {
                    CommandShortcutResult::Mismatch
                } else {
                    CommandShortcutResult::None
                }
            }
            ChordResult::Pending => CommandShortcutResult::Pending,
            ChordResult::Matched(id) => CommandShortcutResult::Matched(id.clone()),
        }
    }

    /// Whether `step` goes on with the pending chord, or runs or starts a shortcut of its own.
    pub(crate) fn accepts(&self, step: KeyStep) -> bool {
        self.matcher.accepts(step)
    }

    /// Whether a shortcut has `step` anywhere in it.
    pub(crate) fn mentions(&self, step: KeyStep) -> bool {
        self.matcher.mentions(step)
    }

    /// Feed a step [`accepts`](Self::accepts) allowed. One that does not go on with a pending chord
    /// ends it and runs or starts its own.
    pub(crate) fn feed_step(
        &mut self,
        step: KeyStep,
        registry: &CommandRegistry,
    ) -> CommandShortcutResult {
        self.sync_registry(registry);
        match self.matcher.advance(step, true) {
            ChordResult::None => CommandShortcutResult::None,
            ChordResult::Pending => {
                self.started |= self.matcher.pending_len() == 1;
                CommandShortcutResult::Pending
            }
            ChordResult::Matched(id) => CommandShortcutResult::Matched(id.clone()),
        }
    }

    pub(crate) fn is_pending(&self) -> bool {
        self.matcher.is_pending()
    }

    /// Whether a key started a chord, rather than continued one, since the last call. A mismatch
    /// that ends one chord and starts another in the same dispatch counts as a start, so the new
    /// chord is timed from its own first key.
    pub(crate) fn take_started(&mut self) -> bool {
        std::mem::take(&mut self.started)
    }

    pub(crate) fn pending_prefix(&self) -> Option<KeyBinding> {
        self.matcher.pending_prefix()
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::str::FromStr;

    use super::{
        CommandBuilder, CommandId, CommandRegistry, CommandShortcutResult, CommandShortcutRuntime,
    };
    use crate::app::input::key_dispatch::CommandConflictPolicy;
    use crate::callback::Callback;
    use crate::core::event::{KeyCode, KeyEvent, KeyMods};
    use crate::input::KeyBinding;

    fn ctrl_key_for_test(ch: char) -> KeyEvent {
        KeyEvent::new(
            KeyCode::Char(ch),
            KeyMods {
                ctrl: true,
                ..KeyMods::default()
            },
        )
    }

    fn key_event_for_test(ch: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(ch), KeyMods::default())
    }

    #[test]
    fn register_replaces_existing_entry_by_id() {
        let registry = CommandRegistry::new();
        let hit_a = Rc::new(Cell::new(false));
        let hit_b = Rc::new(Cell::new(false));

        let hit_a_cb = Rc::clone(&hit_a);
        registry.register(
            CommandBuilder::new("app.test")
                .label("A")
                .handler(Callback::new(move |_| hit_a_cb.set(true)))
                .build(),
        );

        let hit_b_cb = Rc::clone(&hit_b);
        registry.register(
            CommandBuilder::new("app.test")
                .label("B")
                .handler(Callback::new(move |_| hit_b_cb.set(true)))
                .build(),
        );

        assert_eq!(registry.entries().len(), 1);
        assert!(registry.execute("app.test"));
        assert!(!hit_a.get());
        assert!(hit_b.get());
    }

    #[test]
    fn generation_increments_on_mutations() {
        let registry = CommandRegistry::new();
        assert_eq!(registry.generation(), 0);

        registry.register(CommandBuilder::new("a").label("A").build());
        let g1 = registry.generation();
        assert!(g1 > 0);

        assert!(registry.set_enabled("a", false));
        let g2 = registry.generation();
        assert!(g2 > g1);

        assert!(registry.unregister("a").is_some());
        let g3 = registry.generation();
        assert!(g3 > g2);
    }

    #[test]
    fn execute_runs_handler_when_enabled() {
        let registry = CommandRegistry::new();
        let called = Rc::new(Cell::new(false));
        let called_cb = Rc::clone(&called);

        registry.register(
            CommandBuilder::new("run")
                .label("Run")
                .handler(Callback::new(move |_| called_cb.set(true)))
                .build(),
        );

        assert!(registry.execute("run"));
        assert!(called.get());
    }

    #[test]
    fn disabled_command_does_not_execute_until_enabled() {
        let registry = CommandRegistry::new();
        let called = Rc::new(Cell::new(false));
        let called_cb = Rc::clone(&called);

        registry.register(
            CommandBuilder::new("toggle")
                .label("Toggle")
                .enabled(false)
                .handler(Callback::new(move |_| called_cb.set(true)))
                .build(),
        );

        assert!(!registry.execute("toggle"));
        assert!(!called.get());

        assert!(registry.set_enabled("toggle", true));
        assert!(registry.execute("toggle"));
        assert!(called.get());
    }

    #[test]
    fn command_shortcut_conflict_is_stable_first_registered_by_default() {
        let registry = CommandRegistry::new();
        registry.register(
            CommandBuilder::new("first")
                .shortcut(KeyBinding::from_str("ctrl-k").unwrap())
                .build(),
        );
        registry.register(
            CommandBuilder::new("second")
                .shortcut(KeyBinding::from_str("ctrl-k").unwrap())
                .build(),
        );

        let matches = registry.matching_enabled_shortcuts(
            ctrl_key_for_test('k'),
            CommandConflictPolicy::FirstRegistered,
        );
        assert_eq!(matches, vec![CommandId::from("first")]);
    }

    #[test]
    fn command_shortcut_conflict_can_use_highest_priority() {
        let registry = CommandRegistry::new();
        registry.register(
            CommandBuilder::new("low")
                .priority(0)
                .shortcut(KeyBinding::from_str("ctrl-k").unwrap())
                .build(),
        );
        registry.register(
            CommandBuilder::new("high")
                .priority(10)
                .shortcut(KeyBinding::from_str("ctrl-k").unwrap())
                .build(),
        );

        let matches = registry.matching_enabled_shortcuts(
            ctrl_key_for_test('k'),
            CommandConflictPolicy::HighestPriority,
        );
        assert_eq!(matches, vec![CommandId::from("high")]);
    }

    #[test]
    fn command_shortcut_runtime_supports_chords_and_resets_on_generation_change() {
        let registry = CommandRegistry::new();
        registry.register(
            CommandBuilder::new("mux.detach")
                .shortcut(KeyBinding::from_str("ctrl-a d").unwrap())
                .build(),
        );
        let mut runtime =
            CommandShortcutRuntime::new(&registry, CommandConflictPolicy::FirstRegistered);
        std::assert_matches!(
            runtime.feed(ctrl_key_for_test('a'), &registry),
            CommandShortcutResult::Pending
        );
        registry.unregister("mux.detach");
        std::assert_matches!(
            runtime.feed(key_event_for_test('d'), &registry),
            CommandShortcutResult::None
        );
    }
}
