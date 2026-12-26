use std::collections::HashSet;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tui_lipan::automation::AutomationId;
use tui_lipan::prelude::*;
use tui_lipan::{TabIdEvent, TabsOverflow};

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
    Tabs {
        id: Arc<str>,
        label: Arc<str>,
        items: Vec<Arc<str>>,
        selected: Arc<str>,
        disabled: bool,
    },
    Slider {
        id: Arc<str>,
        label: Arc<str>,
        value: f64,
        min: f64,
        max: f64,
        step: f64,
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
    Select { id: Arc<str>, value: String },
    Slide { id: Arc<str>, value: f64 },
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
                | Self::Tabs { id, label, .. }
                | Self::Slider { id, label, .. }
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
            if let Self::Tabs {
                id,
                items,
                selected,
                ..
            } = node
            {
                let mut labels = HashSet::new();
                if items
                    .iter()
                    .any(|item| item.trim().is_empty() || !labels.insert(item))
                {
                    return Err(format!("expected nonempty, unique tab labels for {id}").into());
                }
                if !labels.contains(selected) {
                    return Err(format!("expected an existing selected tab for {id}").into());
                }
            }
            if let Self::Slider {
                id,
                min,
                max,
                step,
                value,
                ..
            } = node
                && (min >= max
                    || !(max - min).is_finite()
                    || *step <= 0.0
                    || value < min
                    || value > max)
            {
                return Err(format!("invalid slider range, value or step for {id}").into());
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
            Self::Tabs {
                id,
                label,
                items,
                selected,
                disabled,
            } => {
                let target = id.clone();
                let tabs = Tabs::new()
                    .tabs(
                        items
                            .iter()
                            .map(|item| Tab::new(item.clone()).id(item.clone())),
                    )
                    .selected_id(ItemId::from(selected.clone()))
                    .overflow(TabsOverflow::Ellipsis)
                    .focusable(true)
                    .disabled(*disabled)
                    .on_select_id(link.callback(move |e: TabIdEvent| Event::Select {
                        id: target.clone(),
                        value: e.id.to_string(),
                    }));
                control(tabs, id, label)
            }
            Self::Slider {
                id,
                label,
                value,
                min,
                max,
                step,
                disabled,
            } => {
                let target = id.clone();
                let slider = Slider::new(*value)
                    .label(label.to_string())
                    .min(*min)
                    .max(*max)
                    .step(*step)
                    .disabled(*disabled)
                    .on_change(link.callback(move |value| Event::Slide {
                        id: target.clone(),
                        value,
                    }));
                control(slider, id, label)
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
