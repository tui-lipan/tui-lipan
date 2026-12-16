use super::Field;
use crate::{Input, InputEvent, Key, StringValidator, TextInput, ValidationError, Validator};
use std::sync::Arc;

/// Identifies one validation attempt. Safe to move into a background command.
/// No field values are retained here.
#[derive(Clone, Debug)]
pub struct ValidationTicket {
    field: Arc<str>,
    attempt: Arc<()>,
}

impl ValidationTicket {
    /// Name of the field being checked.
    pub fn field(&self) -> &str {
        &self.field
    }
}

#[derive(Clone, Default)]
enum Remote {
    #[default]
    Unchecked,
    Pending(Arc<()>),
    Complete(Result<(), ValidationError>),
}

#[derive(Clone)]
struct Entry {
    name: Arc<str>,
    key: Key,
    initial: Arc<str>,
    draft: TextInput,
    touched: bool,
    rules: StringValidator,
    cross: Validator<FormState>,
    remote_required: bool,
    dependencies: Vec<Arc<str>>,
    remote: Remote,
}

impl Entry {
    fn new(name: Arc<str>) -> Self {
        Self {
            key: name.clone().into(),
            name,
            draft: TextInput::default(),
            initial: "".into(),
            touched: false,
            rules: Validator::new(),
            cross: Validator::new(),
            remote_required: false,
            dependencies: Vec::new(),
            remote: Remote::Unchecked,
        }
    }

    fn local_result(&self, form: &FormState) -> Result<(), ValidationError> {
        self.rules.validate(self.draft.text())?;
        self.cross.validate(form)
    }

    fn result(&self, form: &FormState) -> Result<(), ValidationError> {
        self.local_result(form)?;
        if let Remote::Complete(result) = &self.remote {
            return result.clone();
        }
        Ok(())
    }

    fn ready(&self, form: &FormState) -> bool {
        self.result(form).is_ok()
            && match self.remote {
                Remote::Unchecked => !self.remote_required,
                Remote::Pending(_) => false,
                Remote::Complete(_) => true,
            }
    }

    fn reset(&mut self) {
        self.draft = TextInput::new(self.initial.as_ref());
        self.touched = false;
        self.remote = Remote::Unchecked;
    }

    fn dirty(&self) -> bool {
        self.draft.text() != self.initial.as_ref()
    }
}

/// Ordered form model for controlled fields. Keep this in component state.
///
/// Field names are unique within a form and double as default focus keys.
/// Register in focus order. Cross-field rules can inspect any current value.
/// Validation runs on demand, so changing one field also affects its dependents.
#[derive(Clone, Default)]
pub struct FormState {
    fields: Vec<Entry>,
}

impl FormState {
    /// Start with an empty form.
    pub fn new() -> Self {
        Self::default()
    }

    fn get(&self, name: &str) -> Option<&Entry> {
        self.fields.iter().find(|f| f.name.as_ref() == name)
    }

    fn get_mut(&mut self, name: &str) -> Option<&mut Entry> {
        self.fields.iter_mut().find(|f| f.name.as_ref() == name)
    }

    fn register(&mut self, name: Arc<str>) -> &mut Entry {
        let index = self
            .fields
            .iter()
            .position(|f| f.name == name)
            .unwrap_or_else(|| {
                self.fields.push(Entry::new(name));
                self.fields.len() - 1
            });
        &mut self.fields[index]
    }

    /// Register a field or replace its initial and current values, preserving its rules.
    pub fn field(mut self, name: impl Into<Arc<str>>, initial: impl Into<Arc<str>>) -> Self {
        let name = name.into();
        self.invalidate_dependents(&name);
        let entry = self.register(name);
        entry.initial = initial.into();
        entry.reset();
        self
    }

    /// Set a field's ordered text rules. Undeclared fields start empty.
    pub fn validator(mut self, name: impl Into<Arc<str>>, rules: StringValidator) -> Self {
        self.register(name.into()).rules = rules;
        self
    }

    /// Set rules evaluated against the current form after the field's own rules.
    /// Read values from these callbacks, avoiding recursive calls to validation methods.
    pub fn cross_validator(mut self, name: impl Into<Arc<str>>, rules: Validator<Self>) -> Self {
        self.register(name.into()).cross = rules;
        self
    }

    /// Require a successful background check for the current field value before submission.
    pub fn require_async(mut self, name: impl Into<Arc<str>>, required: bool) -> Self {
        self.register(name.into()).remote_required = required;
        self
    }

    /// Invalidate a background check when other values it depends on change.
    /// The field itself is always tracked. Start a new check after changing any dependency.
    pub fn async_dependencies(
        mut self,
        name: impl Into<Arc<str>>,
        names: impl IntoIterator<Item = impl Into<Arc<str>>>,
    ) -> Self {
        let field = self.register(name.into());
        field.dependencies = names.into_iter().map(Into::into).collect();
        field.remote = Remote::Unchecked;
        self
    }

    fn invalidate_dependents(&mut self, name: &str) {
        for field in &mut self.fields {
            if field.name.as_ref() == name
                || field.dependencies.iter().any(|dep| dep.as_ref() == name)
            {
                field.remote = Remote::Unchecked;
            }
        }
    }

    /// Use a distinct focus key, for example when two forms share field names.
    pub fn focus_key(mut self, name: impl Into<Arc<str>>, key: impl Into<Key>) -> Self {
        self.register(name.into()).key = key.into();
        self
    }

    /// Current unmasked text for application logic. Keep secrets out of labels and errors.
    pub fn value(&self, name: &str) -> Option<&str> {
        self.get(name).map(|f| f.draft.text())
    }

    /// Input bound to the current text, cursor and selection.
    pub fn input(&self, name: &str) -> Option<Input> {
        self.get(name).map(|f| Input::bound(&f.draft))
    }

    /// A labelled field with its focus key, pending state and touched error wired in.
    pub fn field_view(&self, name: &str, label: impl Into<Arc<str>>) -> Field {
        let field = Field::new(label);
        let Some(entry) = self.get(name) else {
            return field;
        };
        field
            .focus_key(entry.key.clone())
            .pending(self.pending(name))
            .error(self.visible_error(name).map(|e| e.message))
    }

    /// Apply a text edit or selection change. Returns true only for a changed value.
    pub fn apply(&mut self, name: &str, event: &InputEvent) -> bool {
        let Some(field) = self.get_mut(name) else {
            return false;
        };
        let changed = field.draft.text() != event.value.as_ref();
        event.apply_to(&mut field.draft);
        if changed {
            self.invalidate_dependents(name);
        }
        changed
    }

    /// Replace a value from a non-text control. Returns true only for a changed value.
    pub fn set_value(&mut self, name: &str, value: impl Into<String>) -> bool {
        let Some(field) = self.get_mut(name) else {
            return false;
        };
        let value = value.into();
        if field.draft.text() == value {
            return false;
        }
        field.draft = TextInput::new(value);
        self.invalidate_dependents(name);
        true
    }

    /// Mark a field as visited, typically on blur.
    pub fn touch(&mut self, name: &str) {
        if let Some(entry) = self.get_mut(name) {
            entry.touched = true;
        }
    }

    /// Whether a field has been visited or submitted.
    pub fn touched(&self, name: &str) -> bool {
        self.get(name).is_some_and(|f| f.touched)
    }

    /// Whether the current field value differs from the accepted one.
    pub fn dirty(&self, name: &str) -> bool {
        self.get(name).is_some_and(Entry::dirty)
    }

    /// Whether any value differs from its accepted value.
    pub fn is_dirty(&self) -> bool {
        self.fields.iter().any(Entry::dirty)
    }

    /// First local, cross-field or remote failure, even for an untouched field.
    pub fn error(&self, name: &str) -> Option<ValidationError> {
        self.get(name)?.result(self).err()
    }

    /// First failure after blur or a submission attempt.
    pub fn visible_error(&self, name: &str) -> Option<ValidationError> {
        self.get(name)?.touched.then(|| self.error(name)).flatten()
    }

    /// Whether this value is waiting for a background check.
    pub fn pending(&self, name: &str) -> bool {
        self.get(name)
            .is_some_and(|f| matches!(f.remote, Remote::Pending(_)))
    }

    /// Whether a required check still needs to start for a locally valid field.
    pub fn needs_validation(&self, name: &str) -> bool {
        self.get(name).is_some_and(|field| {
            field.remote_required
                && matches!(field.remote, Remote::Unchecked)
                && field.local_result(self).is_ok()
        })
    }

    /// Start a field-local check if local rules pass. Supersedes any prior attempt.
    /// Pass the ticket to a command and send it back with the result.
    pub fn begin_validation(&mut self, name: &str) -> Option<ValidationTicket> {
        self.get(name)?.local_result(self).ok()?;
        let entry = self.get_mut(name)?;
        let attempt = Arc::new(());
        entry.remote = Remote::Pending(attempt.clone());
        Some(ValidationTicket {
            field: entry.name.clone(),
            attempt,
        })
    }

    /// Apply a command result. Returns false for stale, duplicate or cancelled results.
    pub fn finish_validation(
        &mut self,
        ticket: ValidationTicket,
        result: Result<(), ValidationError>,
    ) -> bool {
        let Some(entry) = self.get_mut(&ticket.field) else {
            return false;
        };
        if !matches!(&entry.remote, Remote::Pending(attempt) if Arc::ptr_eq(attempt, &ticket.attempt))
        {
            return false;
        }
        entry.remote = Remote::Complete(result);
        true
    }

    /// Forget a remote result or invalidate a running check, for example if a dependency changed.
    pub fn invalidate(&mut self, name: &str) {
        if let Some(entry) = self.get_mut(name) {
            entry.remote = Remote::Unchecked;
        }
    }

    /// Focus key of the first invalid, pending, or still unchecked required field.
    pub fn first_invalid(&self) -> Option<Key> {
        self.fields
            .iter()
            .find(|f| !f.ready(self))
            .map(|f| f.key.clone())
    }

    /// Whether every field passes all rules and all required checks have completed.
    pub fn is_valid(&self) -> bool {
        self.first_invalid().is_none()
    }

    /// Reveal all errors and return whether the form can submit.
    /// Use first_invalid to request focus on failure.
    pub fn validate(&mut self) -> bool {
        for field in &mut self.fields {
            field.touched = true;
        }
        self.is_valid()
    }

    /// Accept current values as the new reset point after a successful save.
    pub fn mark_clean(&mut self) {
        for field in &mut self.fields {
            field.initial = field.draft.text().into();
            field.touched = false;
        }
    }

    /// Restore the last accepted values, clearing visits, checks and remote failures.
    pub fn reset(&mut self) {
        for field in &mut self.fields {
            field.reset();
        }
    }
}
