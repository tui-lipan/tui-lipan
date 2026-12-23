//! Layout and validation for controlled forms.
mod state;
pub use state::{FormState, ValidationTicket};

use crate::core::element::{ElementKind, FieldParts};
use crate::{Element, Key, Length, Padding, SemanticLive, SemanticRole, Span, Style, Text, VStack};
use std::sync::Arc;

/// A named group of controls in document order. Use [FormState] for validation.
#[derive(Clone)]
pub struct Form {
    name: Option<Arc<str>>,
    stack: VStack,
}

impl Default for Form {
    fn default() -> Self {
        Self {
            name: None,
            stack: VStack::new().height(Length::Auto).gap(1),
        }
    }
}

impl Form {
    /// Start a form with one row between controls.
    pub fn new() -> Self {
        Self::default()
    }

    /// Set the accessible group name.
    pub fn name(mut self, name: impl Into<Arc<str>>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// Append a field, instruction, section, action or other content.
    pub fn child(mut self, child: impl Into<Element>) -> Self {
        self.stack = self.stack.child(child);
        self
    }

    /// Replace the form contents.
    pub fn children(mut self, children: impl IntoIterator<Item = Element>) -> Self {
        self.stack = self.stack.children(children);
        self
    }

    /// Set the space between children.
    pub fn gap(mut self, rows: u16) -> Self {
        self.stack = self.stack.gap(rows);
        self
    }

    /// Set inner spacing.
    pub fn padding(mut self, padding: impl Into<Padding>) -> Self {
        self.stack = self.stack.padding(padding);
        self
    }

    /// Set form width.
    pub fn width(mut self, width: Length) -> Self {
        self.stack = self.stack.width(width);
        self
    }

    /// Set form height.
    pub fn height(mut self, height: Length) -> Self {
        self.stack = self.stack.height(height);
        self
    }

    /// Set the group's base style.
    pub fn style(mut self, style: Style) -> Self {
        self.stack = self.stack.style(style);
        self
    }
}

impl From<Form> for Element {
    fn from(form: Form) -> Self {
        let mut group = Element::from(form.stack).semantic_role(SemanticRole::Group);
        if let Some(name) = form.name {
            group = group.semantic_name(name);
        }
        group
    }
}

/// A label, optional hint and validation message around any control.
/// A direct Input uses its native error row and invalid state.
#[derive(Clone)]
pub struct Field {
    label: Arc<str>,
    label_content: Option<Element>,
    label_style: Style,
    required: bool,
    required_marker: Arc<str>,
    required_style: Style,
    control: Option<Element>,
    key: Option<Key>,
    help: Option<Element>,
    error: Option<Arc<str>>,
    error_style: Option<Style>,
    reserve: bool,
    pending: bool,
    pending_content: Option<Element>,
    stack: VStack,
}

impl Field {
    /// Create a field with a visible and accessible label.
    pub fn new(label: impl Into<Arc<str>>) -> Self {
        Self {
            label: label.into(),
            label_content: None,
            label_style: Style::default(),
            required: false,
            required_marker: " *".into(),
            required_style: Style::new().bold(),
            control: None,
            key: None,
            help: None,
            error: None,
            error_style: None,
            reserve: false,
            pending: false,
            pending_content: None,
            stack: VStack::new().height(Length::Auto).gap(0),
        }
    }

    /// Set the control. The label names it and the error describes it for screen readers
    /// and automation. App-authored semantic names and automation IDs are preserved.
    pub fn child(mut self, child: impl Into<Element>) -> Self {
        self.control = Some(child.into());
        self
    }

    /// Set a focus key directly on the control.
    pub fn focus_key(mut self, key: impl Into<Key>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// Set the style of the default label.
    pub fn label_style(mut self, style: Style) -> Self {
        self.label_style = style;
        self
    }

    /// Replace the visible label including its marker. The accessible name is unchanged.
    pub fn label_content(mut self, content: impl Into<Element>) -> Self {
        self.label_content = Some(content.into());
        self
    }

    /// Show the required indicator. Configure the matching validator on the model.
    pub fn required(mut self, required: bool) -> Self {
        self.required = required;
        self
    }

    /// Set the localized suffix for a required field, including spacing.
    pub fn required_marker(mut self, marker: impl Into<Arc<str>>) -> Self {
        self.required_marker = marker.into();
        self
    }

    /// Set the style of the required indicator.
    pub fn required_style(mut self, style: Style) -> Self {
        self.required_style = style;
        self
    }

    /// Show instructions under the control.
    pub fn help(mut self, help: impl Into<Element>) -> Self {
        self.help = Some(help.into());
        self
    }

    /// Set the current validation error.
    pub fn error(mut self, error: Option<impl Into<Arc<str>>>) -> Self {
        self.error = error.map(Into::into);
        self
    }

    /// Override the validation message style.
    pub fn error_style(mut self, style: Style) -> Self {
        self.error_style = Some(style);
        self
    }

    /// Keep a row for errors even when valid.
    pub fn reserve_error_row(mut self, reserve: bool) -> Self {
        self.reserve = reserve;
        self
    }

    /// Show the pending indicator while a validation command runs.
    pub fn pending(mut self, pending: bool) -> Self {
        self.pending = pending;
        self
    }

    /// Replace the default checking indicator with custom content.
    pub fn pending_content(mut self, content: impl Into<Element>) -> Self {
        self.pending_content = Some(content.into());
        self
    }

    /// Set space between label, control and supporting content.
    pub fn gap(mut self, rows: u16) -> Self {
        self.stack = self.stack.gap(rows);
        self
    }

    /// Set inner spacing.
    pub fn padding(mut self, padding: impl Into<Padding>) -> Self {
        self.stack = self.stack.padding(padding);
        self
    }

    /// Set the field's width.
    pub fn width(mut self, width: Length) -> Self {
        self.stack = self.stack.width(width);
        self
    }

    /// Set the field's base style.
    pub fn style(mut self, style: Style) -> Self {
        self.stack = self.stack.style(style);
        self
    }
}

impl From<Field> for Element {
    fn from(field: Field) -> Self {
        let name: Arc<str> = if field.required {
            format!("{}{}", field.label, field.required_marker).into()
        } else {
            field.label.clone()
        };
        let label = field.label_content.unwrap_or_else(|| {
            let mut text = Text::new(field.label).style(field.label_style);
            if field.required {
                text = text.span(Span::new(field.required_marker).style(field.required_style));
            }
            text.into()
        });
        let mut stack = field.stack.child(label);
        let has_control = field.control.is_some();
        let mut native_error = false;
        if let Some(mut control) = field.control {
            if let Some(key) = field.key {
                control = control.key(key);
            }
            // A name the app sets wins, even inside a wrapper such as a memo.
            control = control.semantic_default_name(name.clone());
            if let Some(message) = &field.error {
                control = control.semantic_error(message.clone());
            }
            if let ElementKind::Input(input) = &mut control.kind {
                native_error = true;
                if let Some(message) = &field.error {
                    input.error = Some(message.clone());
                }
                if let Some(style) = field.error_style {
                    input.error_style = style;
                }
                input.reserve_error_row |= field.reserve;
                control.clear_caches();
            }
            stack = stack.child(control);
        }
        let error_text = !native_error && field.error.as_ref().is_some_and(|e| !e.is_empty());
        if !native_error && (field.reserve || field.error.is_some()) {
            let message = Text::new(field.error.unwrap_or_default())
                .height(Length::Px(1))
                .style(field.error_style.unwrap_or_else(|| Style::new().bold()));
            let mut message = Element::from(message).semantic_live(SemanticLive::Polite);
            if !error_text {
                // An empty row only holds the space.
                message = message.semantic_hidden();
            }
            stack = stack.child(message);
        }
        if let Some(help) = field.help {
            stack = stack.child(help);
        }
        if field.pending {
            let indicator = field
                .pending_content
                .unwrap_or_else(|| Text::new("Checking…").into());
            stack = stack.child(indicator.semantic_live(SemanticLive::Polite));
        }
        let group = Element::from(stack)
            .semantic_role(SemanticRole::Group)
            .semantic_default_name(name);
        if !has_control {
            return group;
        }
        group.semantic_field(FieldParts {
            control: 1,
            error: error_text.then_some(2),
        })
    }
}
