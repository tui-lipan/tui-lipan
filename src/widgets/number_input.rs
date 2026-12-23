//! Numeric drafts, acceptance and cancellation on top of the single-line editor.
use crate::{
    Callback, Element, Input, InputEvent, KeyCode, KeyEvent, KeyHandler, Length, SemanticRange,
    Style, TextInput, ValidationError, Validator,
};
use std::sync::Arc;

/// The action that produced a numeric field update.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum NumberInputAction {
    /// Text or selection changed, including paste.
    Edit,
    /// Enter accepted the draft or exposed a validation error.
    Submit,
    /// Focus left the input with commit on blur enabled.
    Blur,
    /// The user requested an increment or decrement.
    Step,
    /// Escape restored the accepted text.
    Cancel,
}

/// A complete proposed numeric state. Apply this through [NumberInputState::apply].
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct NumberInputEvent {
    /// Updated draft, including cursor and selection.
    pub draft: InputEvent,
    /// Last accepted number, unchanged on edits and failed commits.
    pub value: Option<f64>,
    /// Reason for this update.
    pub action: NumberInputAction,
    /// Failure on submit, blur or stepping.
    pub error: Option<ValidationError>,
}

/// State bundle with independent committed value and editable text.
#[derive(Clone, Debug, Default)]
pub struct NumberInputState {
    value: Option<f64>,
    draft: TextInput,
    error: Option<ValidationError>,
}

impl NumberInputState {
    /// Start with a finite accepted number or an empty field.
    pub fn new(value: impl Into<Option<f64>>) -> Self {
        let value = value.into().filter(|v| v.is_finite());
        Self {
            value,
            draft: TextInput::new(number_text(value)),
            error: None,
        }
    }

    /// The accepted number.
    pub fn value(&self) -> Option<f64> {
        self.value
    }

    /// Text, cursor and selection while editing.
    pub fn draft(&self) -> &TextInput {
        &self.draft
    }

    /// Error from the last commit attempt.
    pub fn error(&self) -> Option<&ValidationError> {
        self.error.as_ref()
    }

    /// Accept a proposed update from the control.
    pub fn apply(&mut self, event: &NumberInputEvent) {
        self.value = event.value;
        self.draft.apply(&event.draft);
        self.error = event.error.clone();
    }
}

fn number_text(value: Option<f64>) -> String {
    value.map(|v| v.to_string()).unwrap_or_default()
}

#[derive(Clone)]
struct Rules {
    min: f64,
    max: f64,
    step: f64,
    validator: Validator<f64>,
    message: Arc<str>,
    required: bool,
}

impl Rules {
    fn accept(&self, proposed: Option<f64>) -> Result<f64, ValidationError> {
        let Some(value) = proposed.filter(|v| v.is_finite() && *v >= self.min && *v <= self.max)
        else {
            return Err(ValidationError {
                message: self.message.clone(),
            });
        };
        self.validator.validate(&value)?;
        Ok(value)
    }

    /// What assistive technology reads. It has a step exactly when stepping can work.
    fn range(&self, value: Option<f64>) -> SemanticRange {
        SemanticRange::new(value, self.min, self.max, Some(self.step))
    }

    fn step(&self, value: f64, direction: f64) -> Option<f64> {
        let step = self.range(None).step?;
        // Avoid exposing 0.30000000000000004 when stepping from 0.2 by 0.1.
        let decimals = |v: f64| {
            v.to_string()
                .split_once('.')
                .map_or(0, |(_, frac)| frac.len())
        };
        let places = decimals(step).max(decimals(value));
        let next = value + direction * step;
        let next = if places <= 15 {
            let scale = 10_f64.powi(places as i32);
            if (next * scale).abs() < (1_u64 << 53) as f64 {
                (next * scale).round() / scale
            } else {
                next
            }
        } else {
            next
        };
        Some(next.clamp(self.min, self.max))
    }
}

/// A controlled numeric editor. Keep a [NumberInputState] in component state and
/// apply every [NumberInputEvent]. Free-form edits never replace the accepted value.
#[derive(Clone)]
pub struct NumberInput {
    state: NumberInputState,
    input: Input,
    rules: Rules,
    commit_on_blur: bool,
    on_change: Option<Callback<NumberInputEvent>>,
}

impl NumberInput {
    /// Create an editor with a finite initial value or an empty draft.
    pub fn new(value: impl Into<Option<f64>>) -> Self {
        Self::bound(&NumberInputState::new(value))
    }

    /// Bind the accepted value, draft, cursor, selection and error.
    pub fn bound(state: &NumberInputState) -> Self {
        Self {
            state: state.clone(),
            input: Input::new(""),
            rules: Rules {
                min: f64::NEG_INFINITY,
                max: f64::INFINITY,
                step: 1.0,
                validator: Validator::new(),
                message: "Enter a number in range".into(),
                required: false,
            },
            commit_on_blur: true,
            on_change: None,
        }
    }

    /// Replace the input template to configure borders, prefix, suffix, focus or other chrome.
    /// Binding, change, error and submit are managed by the numeric editor.
    pub fn input(mut self, input: Input) -> Self {
        self.input = input;
        self
    }

    /// Replace just the draft, preserving the accepted value.
    pub fn draft(mut self, draft: impl Into<String>) -> Self {
        self.state.draft = TextInput::new(draft);
        self
    }

    /// Inclusive lower bound for commit and stepping.
    pub fn min(mut self, value: f64) -> Self {
        self.rules.min = value;
        self
    }

    /// Inclusive upper bound for commit and stepping.
    pub fn max(mut self, value: f64) -> Self {
        self.rules.max = value;
        self
    }

    /// Positive finite arrow-key increment. Page keys step ten times as far.
    pub fn step(mut self, value: f64) -> Self {
        self.rules.step = value;
        self
    }

    /// Run application rules after parsing and checking bounds.
    pub fn validator(mut self, validator: Validator<f64>) -> Self {
        self.rules.validator = validator;
        self
    }

    /// Reject an empty field on commit with the invalid message. By default an empty
    /// field commits no value.
    pub fn required(mut self, required: bool) -> Self {
        self.rules.required = required;
        self
    }

    /// Localize the parse, bounds and required error.
    pub fn invalid_message(mut self, message: impl Into<Arc<str>>) -> Self {
        self.rules.message = message.into();
        self
    }

    /// Whether leaving the input attempts a commit. Defaults to true.
    pub fn commit_on_blur(mut self, enabled: bool) -> Self {
        self.commit_on_blur = enabled;
        self
    }

    /// Receive both draft edits and commit decisions.
    pub fn on_change(mut self, cb: Callback<NumberInputEvent>) -> Self {
        self.on_change = Some(cb);
        self
    }

    /// Set input width.
    pub fn width(mut self, width: Length) -> Self {
        self.input = self.input.width(width);
        self
    }

    /// Disable interaction.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.input = self.input.disabled(disabled);
        self
    }

    /// Set the disabled input style.
    pub fn disabled_style(mut self, style: Style) -> Self {
        self.input = self.input.disabled_style(style);
        self
    }

    /// Intercept keys before numeric stepping and editing.
    pub fn on_key(mut self, handler: KeyHandler) -> Self {
        self.input = self.input.key_interceptor(handler);
        self
    }

    /// Set focus eligibility.
    pub fn focusable(mut self, focusable: bool) -> Self {
        self.input = self.input.focusable(focusable);
        self
    }

    /// Set Tab traversal eligibility.
    pub fn tab_stop(mut self, tab_stop: bool) -> Self {
        self.input = self.input.tab_stop(tab_stop);
        self
    }

    /// Run when the input gains focus.
    pub fn on_focus(mut self, cb: Callback<()>) -> Self {
        self.input = self.input.on_focus(cb);
        self
    }

    /// Run after any blur validation attempt.
    pub fn on_blur(mut self, cb: Callback<()>) -> Self {
        self.input = self.input.on_blur(cb);
        self
    }
}

#[derive(Clone)]
struct Editor {
    rules: Rules,
    value: Option<f64>,
    current: InputEvent,
    callback: Callback<NumberInputEvent>,
}

impl Editor {
    fn emit(&self, action: NumberInputAction, draft: InputEvent, delta: Option<f64>) {
        use NumberInputAction::*;
        let mut event = NumberInputEvent {
            action,
            draft,
            value: self.value,
            error: None,
        };
        if action != Edit {
            if action != Cancel {
                let parsed = event
                    .draft
                    .value
                    .trim()
                    .parse::<f64>()
                    .ok()
                    .filter(|v| v.is_finite());
                let candidate = match delta {
                    Some(direction) => self
                        .rules
                        .step(parsed.or(self.value).unwrap_or_default(), direction),
                    None => parsed,
                };
                let cleared = delta.is_none() && event.draft.value.trim().is_empty();
                if cleared && !self.rules.required {
                    event.value = None;
                } else {
                    match self.rules.accept(candidate) {
                        Ok(value) => event.value = Some(value),
                        Err(error) => event.error = Some(error),
                    }
                }
            }
            if event.error.is_none() {
                let text = number_text(event.value);
                event.draft = InputEvent {
                    cursor: text.len(),
                    value: text.into(),
                    anchor: None,
                };
            }
        }
        self.callback.emit(event);
    }

    fn handle(&self, key: KeyEvent) -> bool {
        if !key.mods.is_empty() {
            return false;
        }
        let delta = match key.code {
            KeyCode::Esc => None,
            KeyCode::Up => Some(1.0),
            KeyCode::Down => Some(-1.0),
            KeyCode::PageUp => Some(10.0),
            KeyCode::PageDown => Some(-10.0),
            _ => return false,
        };
        self.emit(
            if delta.is_some() {
                NumberInputAction::Step
            } else {
                NumberInputAction::Cancel
            },
            self.current.clone(),
            delta,
        );
        true
    }
}

impl From<NumberInput> for Element {
    fn from(number: NumberInput) -> Self {
        let state = number.state;
        let range = number.rules.range(state.value);
        let mut input = number
            .input
            .bind(&state.draft)
            .error(state.error.map(|e| e.message));
        input.on_change = None;
        input.on_submit = None;
        let Some(callback) = number.on_change else {
            return Element::from(input.read_only(true)).semantic_range(range);
        };
        let editor = Editor {
            rules: number.rules,
            current: InputEvent {
                value: input.value.clone(),
                cursor: input.cursor,
                anchor: input.anchor,
            },
            value: state.value,
            callback,
        };
        let edit = editor.clone();
        let submit = editor.clone();
        input = input
            .on_change(Callback::new(move |ev| {
                edit.emit(NumberInputAction::Edit, ev, None)
            }))
            .on_submit(Callback::new(move |ev| {
                submit.emit(NumberInputAction::Submit, ev, None)
            }));
        if number.commit_on_blur && !input.disabled && !input.read_only {
            let blur = editor.clone();
            let after = input.on_blur.take();
            input = input.on_blur(Callback::new(move |_| {
                blur.emit(NumberInputAction::Blur, blur.current.clone(), None);
                if let Some(cb) = &after {
                    cb.emit(());
                }
            }));
        }
        let before = input.key_interceptor.take();
        Element::from(input.key_interceptor(KeyHandler::new(move |key| {
            before.as_ref().is_some_and(|cb| cb.handle(key)) || editor.handle(key)
        })))
        .semantic_range(range)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[test]
    fn an_empty_commit_clears_the_value_unless_required() {
        for (required, value, failed) in [(false, None, false), (true, Some(3.0), true)] {
            let seen = Rc::new(RefCell::new(None));
            let sink = seen.clone();
            let editor = Editor {
                rules: NumberInput::new(None).required(required).rules,
                value: Some(3.0),
                current: InputEvent {
                    value: " ".into(),
                    cursor: 1,
                    anchor: None,
                },
                callback: Callback::new(move |event| *sink.borrow_mut() = Some(event)),
            };
            editor.emit(NumberInputAction::Blur, editor.current.clone(), None);
            let event = seen.borrow_mut().take().unwrap();
            assert_eq!((event.value, event.error.is_some()), (value, failed));
        }
    }
}
