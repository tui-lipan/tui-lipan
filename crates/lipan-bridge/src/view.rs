use std::collections::HashSet;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tui_lipan::automation::AutomationId;
use tui_lipan::prelude::*;

use crate::Result;

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum Node {
    Stack {
        horizontal: bool,
        children: Vec<Node>,
        gap: u8,
        padding: u8,
        border: bool,
    },
    Text {
        value: Arc<str>,
        bold: bool,
        color: Option<String>,
    },
    Button {
        id: Arc<str>,
        label: Arc<str>,
        disabled: bool,
    },
    Checkbox {
        id: Arc<str>,
        label: Arc<str>,
        checked: bool,
        disabled: bool,
    },
    Input {
        id: Arc<str>,
        label: Arc<str>,
        value: Arc<str>,
        placeholder: Arc<str>,
        submit: bool,
        masked: bool,
        disabled: bool,
    },
}

#[derive(Serialize)]
#[serde(tag = "event", rename_all = "lowercase")]
pub enum Event {
    Press { id: Arc<str> },
    Change { id: Arc<str>, value: Arc<str> },
    Submit { id: Arc<str>, value: Arc<str> },
    Toggle { id: Arc<str>, value: bool },
}

impl Node {
    pub fn validate(&self) -> Result<()> {
        let mut ids = HashSet::new();
        let mut pending = vec![(self, 1)];
        while let Some((node, depth)) = pending.pop() {
            if depth > 24 {
                return Err("view exceeds 24 levels".into());
            }
            match node {
                Self::Stack { children, .. } => {
                    pending.extend(children.iter().map(|child| (child, depth + 1)));
                }
                Self::Text { color, .. } => {
                    if color
                        .as_ref()
                        .is_some_and(|hex| Color::hex(hex) == Color::Reset)
                    {
                        return Err("expected an RGB hex color".into());
                    }
                }
                Self::Button { id, label, .. }
                | Self::Checkbox { id, label, .. }
                | Self::Input { id, label, .. } => {
                    AutomationId::try_new(id.clone())?;
                    if !ids.insert(id) {
                        return Err(format!("duplicate control ID: {id}").into());
                    }
                    if label.trim().is_empty() {
                        return Err(format!("missing accessible label for {id}").into());
                    }
                }
            }
        }
        Ok(())
    }

    pub fn element(&self, link: &Link<Event>) -> Element {
        match self {
            Self::Stack {
                horizontal,
                children,
                gap,
                padding,
                border,
            } => {
                let items = children.iter().map(|child| child.element(link));
                if *horizontal {
                    HStack::new()
                        .height(Length::Auto)
                        .children(items)
                        .padding(u16::from(*padding))
                        .gap(u16::from(*gap))
                        .border(*border)
                        .into()
                } else {
                    VStack::new()
                        .children(items)
                        .padding(u16::from(*padding))
                        .gap(u16::from(*gap))
                        .border(*border)
                        .into()
                }
            }
            Self::Text { value, bold, color } => {
                let mut style = Style::new();
                if *bold {
                    style = style.bold();
                }
                if let Some(hex) = color {
                    style = style.fg(Color::hex(hex));
                }
                Text::new(value.clone()).style(style).into()
            }
            Self::Button {
                id,
                label,
                disabled,
            } => {
                let target = id.clone();
                let button = Button::new(label.clone())
                    .disabled(*disabled)
                    .on_click(link.callback(move |_| Event::Press { id: target.clone() }));
                control(button, id, label)
            }
            Self::Checkbox {
                id,
                label,
                checked,
                disabled,
            } => {
                let target = id.clone();
                let checkbox = Checkbox::new(*checked)
                    .label(label.clone())
                    .disabled(*disabled)
                    .on_toggle(link.callback(move |e: CheckboxEvent| Event::Toggle {
                        id: target.clone(),
                        value: e.state.is_checked(),
                    }));
                control(checkbox, id, label)
            }
            Self::Input {
                id,
                label,
                value,
                placeholder,
                submit,
                masked,
                disabled,
            } => {
                let target = id.clone();
                let mut input = Input::new(value.clone())
                    .placeholder(placeholder.clone())
                    .disabled(*disabled)
                    .mask(masked.then_some('•'))
                    .on_change(link.callback(move |e: InputEvent| Event::Change {
                        id: target.clone(),
                        value: e.value,
                    }));
                if *submit {
                    let target = id.clone();
                    input = input.on_submit(link.callback(move |e: InputEvent| Event::Submit {
                        id: target.clone(),
                        value: e.value,
                    }));
                }
                control(input, id, label).sensitive_value(*masked)
            }
        }
    }
}

fn control(widget: impl Into<Element>, id: &Arc<str>, label: &Arc<str>) -> Element {
    widget
        .into()
        .key(id.clone())
        .automation_id(id.clone())
        .semantic_name(label.clone())
}
