use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tui_lipan::automation::AutomationId;
use tui_lipan::prelude::*;
use tui_lipan::{NumberInputAction, NumberInputEvent, NumberInputState, TabIdEvent, TabsOverflow};

use crate::Result;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tone {
    Muted,
    Accent,
    Success,
    Warning,
    Error,
}

impl Tone {
    fn style(self, theme: &Theme) -> Style {
        match self {
            Self::Muted => theme.muted,
            Self::Accent => theme.accent,
            Self::Success => Style::new().fg(theme.status.success),
            Self::Warning => Style::new().fg(theme.status.warning),
            Self::Error => Style::new().fg(theme.status.error),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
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
        #[serde(default)]
        color: Option<String>,
        #[serde(default)]
        tone: Option<Tone>,
    },
    Progress {
        value: f64,
        #[serde(default)]
        label: Option<Arc<str>>,
        #[serde(default)]
        tone: Option<Tone>,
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
    TextArea {
        id: Arc<str>,
        label: Arc<str>,
        value: Arc<str>,
        placeholder: Arc<str>,
        rows: Option<u16>,
        wrap: bool,
        border: bool,
        read_only: bool,
        disabled: bool,
    },
    Number {
        id: Arc<str>,
        label: Arc<str>,
        value: Option<f64>,
        min: Option<f64>,
        max: Option<f64>,
        step: f64,
        placeholder: Arc<str>,
        required: bool,
        disabled: bool,
    },
    Select {
        id: Arc<str>,
        label: Arc<str>,
        options: Vec<Arc<str>>,
        selected: Option<Arc<str>>,
        placeholder: Arc<str>,
        disabled: bool,
    },
    Radio {
        id: Arc<str>,
        label: Arc<str>,
        options: Vec<Arc<str>>,
        selected: Option<Arc<str>>,
        horizontal: bool,
        disabled: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "event", rename_all = "lowercase")]
pub enum Event {
    Press { id: Arc<str> },
    Change { id: Arc<str>, value: Arc<str> },
    Submit { id: Arc<str>, value: Arc<str> },
    Toggle { id: Arc<str>, value: bool },
    Select { id: Arc<str>, value: String },
    Slide { id: Arc<str>, value: f64 },
    Number { id: Arc<str>, value: Option<f64> },
}

pub enum BridgeMsg {
    Peer(Event),
    SelectToggle {
        id: Arc<str>,
        open: bool,
    },
    NumberEdit {
        id: Arc<str>,
        event: NumberInputEvent,
    },
    Ignore,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum LocalValue {
    Text(Arc<str>),
    Bool(bool),
    Float(f64),
    Choice(Arc<str>),
}

#[derive(Debug, Clone)]
pub(crate) struct PendingEdit {
    pub(crate) seq: u64,
    pub(crate) value: Option<LocalValue>,
}

#[derive(Default)]
pub(crate) struct RenderOptions<'a> {
    pub(crate) surface: Option<&'a str>,
    pub(crate) pending: Option<&'a HashMap<Arc<str>, PendingEdit>>,
    pub(crate) embedded: bool,
}

struct NumberEntry {
    state: NumberInputState,
    prop_value: Option<f64>,
    emitted_value: Option<f64>,
    pending_sync: bool,
}

#[derive(Default)]
pub struct WidgetState {
    open_selects: HashSet<Arc<str>>,
    numbers: HashMap<Arc<str>, NumberEntry>,
}

fn opt_f64_eq(a: Option<f64>, b: Option<f64>) -> bool {
    match (a, b) {
        (Some(x), Some(y)) => x == y,
        (None, None) => true,
        _ => false,
    }
}

impl WidgetState {
    pub fn sync(&mut self, root: &Node) {
        self.sync_with_pending(root, None);
    }

    pub(crate) fn sync_with_pending(
        &mut self,
        root: &Node,
        pending: Option<&HashMap<Arc<str>, PendingEdit>>,
    ) {
        let mut enabled_selects = HashSet::new();
        let mut seen_numbers = HashSet::new();
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            match node {
                Node::Stack { children, .. } => stack.extend(children),
                Node::Select {
                    id,
                    disabled: false,
                    ..
                } => {
                    enabled_selects.insert(id.clone());
                }
                Node::Number { id, value, .. } => {
                    seen_numbers.insert(id.clone());
                    let is_pending = pending.is_some_and(|map| map.contains_key(id));
                    match self.numbers.get_mut(id) {
                        Some(entry) => {
                            if is_pending {
                                continue;
                            }
                            if !opt_f64_eq(entry.prop_value, *value) {
                                if !opt_f64_eq(entry.state.value(), *value) {
                                    entry.state = NumberInputState::new(*value);
                                }
                                entry.prop_value = *value;
                                entry.emitted_value = *value;
                                entry.pending_sync = false;
                            } else if entry.pending_sync {
                                if !opt_f64_eq(entry.state.value(), *value) {
                                    entry.state = NumberInputState::new(*value);
                                }
                                entry.emitted_value = *value;
                                entry.pending_sync = false;
                            }
                        }
                        None => {
                            self.numbers.insert(
                                id.clone(),
                                NumberEntry {
                                    state: NumberInputState::new(*value),
                                    prop_value: *value,
                                    emitted_value: *value,
                                    pending_sync: false,
                                },
                            );
                        }
                    }
                }
                _ => {}
            }
        }
        self.open_selects.retain(|id| enabled_selects.contains(id));
        self.numbers.retain(|id, _| seen_numbers.contains(id));
    }

    pub fn set_select_open(&mut self, id: Arc<str>, open: bool) {
        if open {
            self.open_selects.clear();
            self.open_selects.insert(id);
        } else {
            self.open_selects.remove(&id);
        }
    }

    pub fn apply_number(&mut self, id: Arc<str>, event: NumberInputEvent) -> Option<Event> {
        let entry = self
            .numbers
            .entry(id.clone())
            .or_insert_with(|| NumberEntry {
                state: NumberInputState::new(event.value),
                prop_value: event.value,
                emitted_value: event.value,
                pending_sync: false,
            });
        entry.state.apply(&event);
        if matches!(
            event.action,
            NumberInputAction::Edit | NumberInputAction::Cancel
        ) || event.error.is_some()
        {
            return None;
        }
        if !opt_f64_eq(event.value, entry.emitted_value) {
            entry.emitted_value = event.value;
            entry.pending_sync = true;
            return Some(Event::Number {
                id,
                value: event.value,
            });
        }
        None
    }
}

fn validate_choices(
    kind: &str,
    id: &Arc<str>,
    items: &[Arc<str>],
    selected: Option<&Arc<str>>,
) -> Result<()> {
    let mut labels = HashSet::new();
    if items.is_empty()
        || items
            .iter()
            .any(|item| item.trim().is_empty() || !labels.insert(item))
    {
        return Err(format!("expected nonempty, unique {kind} options for {id}").into());
    }
    if let Some(selected) = selected
        && !labels.contains(selected)
    {
        return Err(format!("expected an existing selected {kind} option for {id}").into());
    }
    Ok(())
}

pub(crate) fn scoped_automation_id(surface: &str, id: &str) -> String {
    format!("{surface}/{id}")
}

impl Node {
    pub fn validate(&self) -> Result<()> {
        self.validate_for_surface(None)
    }

    pub fn validate_for_surface(&self, surface: Option<&str>) -> Result<()> {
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
                Self::Text { color, tone, .. } => {
                    if color.is_some() && tone.is_some() {
                        return Err("text cannot specify both color and tone".into());
                    }
                    if color
                        .as_ref()
                        .is_some_and(|hex| Color::hex(hex) == Color::Reset)
                    {
                        return Err("expected an RGB hex color".into());
                    }
                }
                Self::Progress { value, .. } => {
                    if !value.is_finite() || !(0.0..=1.0).contains(value) {
                        return Err("expected progress value in 0..=1".into());
                    }
                }
                Self::Button { id, label, .. }
                | Self::Checkbox { id, label, .. }
                | Self::Tabs { id, label, .. }
                | Self::Slider { id, label, .. }
                | Self::Input { id, label, .. }
                | Self::TextArea { id, label, .. }
                | Self::Number { id, label, .. }
                | Self::Select { id, label, .. }
                | Self::Radio { id, label, .. } => {
                    AutomationId::try_new(id.clone())?;
                    if let Some(surface) = surface {
                        AutomationId::try_new(scoped_automation_id(surface, id))?;
                    }
                    if !ids.insert(id) {
                        return Err(format!("duplicate control ID: {id}").into());
                    }
                    if label.trim().is_empty() {
                        return Err(format!("missing accessible label for {id}").into());
                    }
                }
            }
            match node {
                Self::Tabs {
                    id,
                    items,
                    selected,
                    ..
                } => validate_choices("tab", id, items, Some(selected))?,
                Self::Select {
                    id,
                    options,
                    selected,
                    ..
                } => validate_choices("select", id, options, selected.as_ref())?,
                Self::Radio {
                    id,
                    options,
                    selected,
                    ..
                } => validate_choices("radio", id, options, selected.as_ref())?,
                Self::Slider {
                    id,
                    min,
                    max,
                    step,
                    value,
                    ..
                } if min >= max
                    || !(max - min).is_finite()
                    || *step <= 0.0
                    || !step.is_finite()
                    || !value.is_finite()
                    || value < min
                    || value > max =>
                {
                    return Err(format!("invalid slider range, value or step for {id}").into());
                }
                Self::TextArea {
                    id,
                    rows: Some(rows),
                    ..
                } if !(1..=256).contains(rows) => {
                    return Err(format!("expected textarea rows 1..256 for {id}").into());
                }
                Self::Number {
                    id,
                    value,
                    min,
                    max,
                    step,
                    ..
                } => {
                    let bounds_ok = min.is_none_or(|v| v.is_finite())
                        && max.is_none_or(|v| v.is_finite())
                        && value.is_none_or(|v| v.is_finite())
                        && step.is_finite()
                        && *step > 0.0
                        && match (min, max) {
                            (Some(lo), Some(hi)) => lo < hi && (hi - lo).is_finite(),
                            _ => true,
                        }
                        && match value {
                            Some(v) => {
                                min.is_none_or(|lo| *v >= lo) && max.is_none_or(|hi| *v <= hi)
                            }
                            None => true,
                        };
                    if !bounds_ok {
                        return Err(format!("invalid number range, value or step for {id}").into());
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    pub(crate) fn collect_control_ids(&self, out: &mut HashSet<Arc<str>>) {
        let mut stack = vec![self];
        while let Some(node) = stack.pop() {
            match node {
                Self::Stack { children, .. } => stack.extend(children),
                Self::Text { .. } | Self::Progress { .. } => {}
                Self::Button { id, .. }
                | Self::Checkbox { id, .. }
                | Self::Tabs { id, .. }
                | Self::Slider { id, .. }
                | Self::Input { id, .. }
                | Self::TextArea { id, .. }
                | Self::Number { id, .. }
                | Self::Select { id, .. }
                | Self::Radio { id, .. } => {
                    out.insert(id.clone());
                }
            }
        }
    }

    pub fn element(&self, link: &Link<BridgeMsg>, state: &WidgetState, theme: &Theme) -> Element {
        self.element_with(link, state, theme, &RenderOptions::default())
    }

    pub(crate) fn element_with(
        &self,
        link: &Link<BridgeMsg>,
        state: &WidgetState,
        theme: &Theme,
        opts: &RenderOptions<'_>,
    ) -> Element {
        let local_value = |id: &Arc<str>| -> Option<&LocalValue> {
            opts.pending
                .and_then(|map| map.get(id))
                .and_then(|edit| edit.value.as_ref())
        };
        match self {
            Self::Stack {
                horizontal,
                children,
                gap,
                padding,
                border,
            } => {
                let items = children
                    .iter()
                    .map(|child| child.element_with(link, state, theme, opts));
                if *horizontal {
                    HStack::new()
                        .height(Length::Auto)
                        .children(items)
                        .padding(u16::from(*padding))
                        .gap(u16::from(*gap))
                        .border(*border)
                        .into()
                } else {
                    let mut stack = VStack::new()
                        .children(items)
                        .padding(u16::from(*padding))
                        .gap(u16::from(*gap))
                        .border(*border);
                    if opts.embedded {
                        stack = stack.height(Length::Auto);
                    }
                    stack.into()
                }
            }
            Self::Text {
                value,
                bold,
                color,
                tone,
            } => {
                let mut style = match (color, tone) {
                    (Some(hex), None) => Style::new().fg(Color::hex(hex)),
                    (None, Some(tone)) => tone.style(theme),
                    _ => Style::new(),
                };
                if *bold {
                    style = style.bold();
                }
                let mut text = Text::new(value.clone()).style(style);
                if opts.embedded {
                    text = text.overflow(Overflow::Wrap);
                }
                text.into()
            }
            Self::Progress { value, label, tone } => {
                let mut bar = ProgressBar::new(*value).height(Length::Px(1));
                if let Some(label) = label
                    && !label.is_empty()
                {
                    bar = bar.label(label.to_string());
                }
                if let Some(tone) = tone {
                    bar = bar.filled_style(tone.style(theme));
                }
                bar.into()
            }
            Self::Button {
                id,
                label,
                disabled,
            } => {
                let target = id.clone();
                let button = Button::new(label.clone()).disabled(*disabled).on_click(
                    link.callback(move |_| BridgeMsg::Peer(Event::Press { id: target.clone() })),
                );
                control(button, id, label, opts.surface)
            }
            Self::Checkbox {
                id,
                label,
                checked,
                disabled,
            } => {
                let effective = match local_value(id) {
                    Some(LocalValue::Bool(val)) => *val,
                    _ => *checked,
                };
                let target = id.clone();
                let checkbox = Checkbox::new(effective)
                    .label(label.clone())
                    .disabled(*disabled)
                    .on_toggle(link.callback(move |e: CheckboxEvent| {
                        BridgeMsg::Peer(Event::Toggle {
                            id: target.clone(),
                            value: e.state.is_checked(),
                        })
                    }));
                control(checkbox, id, label, opts.surface)
            }
            Self::Tabs {
                id,
                label,
                items,
                selected,
                disabled,
            } => {
                let effective = match local_value(id) {
                    Some(LocalValue::Choice(choice)) if items.contains(choice) => choice.clone(),
                    _ => selected.clone(),
                };
                let target = id.clone();
                let tabs = Tabs::new()
                    .tabs(
                        items
                            .iter()
                            .map(|item| Tab::new(item.clone()).id(item.clone())),
                    )
                    .selected_id(ItemId::from(effective))
                    .overflow(TabsOverflow::Ellipsis)
                    .focusable(true)
                    .disabled(*disabled)
                    .on_select_id(link.callback(move |e: TabIdEvent| {
                        BridgeMsg::Peer(Event::Select {
                            id: target.clone(),
                            value: e.id.to_string(),
                        })
                    }));
                control(tabs, id, label, opts.surface)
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
                let effective = match local_value(id) {
                    Some(LocalValue::Float(val)) => val.clamp(*min, *max),
                    _ => *value,
                };
                let target = id.clone();
                let slider = Slider::new(effective)
                    .label(label.to_string())
                    .min(*min)
                    .max(*max)
                    .step(*step)
                    .disabled(*disabled)
                    .on_change(link.callback(move |value| {
                        BridgeMsg::Peer(Event::Slide {
                            id: target.clone(),
                            value,
                        })
                    }));
                control(slider, id, label, opts.surface)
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
                let effective = match local_value(id) {
                    Some(LocalValue::Text(text)) => text.clone(),
                    _ => value.clone(),
                };
                let target = id.clone();
                let mut input = Input::new(effective)
                    .placeholder(placeholder.clone())
                    .disabled(*disabled)
                    .mask(masked.then_some('•'))
                    .on_change(link.callback(move |e: InputEvent| {
                        BridgeMsg::Peer(Event::Change {
                            id: target.clone(),
                            value: e.value,
                        })
                    }));
                if *submit {
                    let target = id.clone();
                    input = input.on_submit(link.callback(move |e: InputEvent| {
                        BridgeMsg::Peer(Event::Submit {
                            id: target.clone(),
                            value: e.value,
                        })
                    }));
                }
                control(input, id, label, opts.surface).sensitive_value(*masked)
            }
            Self::TextArea {
                id,
                label,
                value,
                placeholder,
                rows,
                wrap,
                border,
                read_only,
                disabled,
            } => {
                let effective = match local_value(id) {
                    Some(LocalValue::Text(text)) => text.clone(),
                    _ => value.clone(),
                };
                let target = id.clone();
                let current = effective.clone();
                let mut area = TextArea::new(effective)
                    .wrap(*wrap)
                    .border(*border)
                    .read_only(*read_only)
                    .disabled(*disabled)
                    .on_change(link.callback(move |e: TextAreaEvent| {
                        if e.value == current {
                            BridgeMsg::Ignore
                        } else {
                            BridgeMsg::Peer(Event::Change {
                                id: target.clone(),
                                value: e.value,
                            })
                        }
                    }));
                if !placeholder.is_empty() {
                    area = area.placeholder(placeholder.clone());
                }
                if let Some(rows) = *rows {
                    let height = rows.saturating_add(if *border { 2 } else { 0 });
                    area = area.height(Length::Px(height));
                }
                control(area, id, label, opts.surface)
            }
            Self::Number {
                id,
                label,
                value,
                min,
                max,
                step,
                placeholder,
                required,
                disabled,
            } => {
                let target = id.clone();
                let fallback;
                let number_state = match state.numbers.get(id) {
                    Some(entry) => &entry.state,
                    None => {
                        fallback = NumberInputState::new(*value);
                        &fallback
                    }
                };
                let mut template = Input::new("");
                if !placeholder.is_empty() {
                    template = template.placeholder(placeholder.clone());
                }
                let mut number = NumberInput::bound(number_state)
                    .input(template)
                    .step(*step)
                    .required(*required)
                    .disabled(*disabled)
                    .on_change(link.callback(move |event: NumberInputEvent| {
                        BridgeMsg::NumberEdit {
                            id: target.clone(),
                            event,
                        }
                    }));
                if let Some(lo) = *min {
                    number = number.min(lo);
                }
                if let Some(hi) = *max {
                    number = number.max(hi);
                }
                control(number, id, label, opts.surface)
            }
            Self::Select {
                id,
                label,
                options,
                selected,
                placeholder,
                disabled,
            } => {
                let effective = match local_value(id) {
                    Some(LocalValue::Choice(choice)) if options.contains(choice) => {
                        Some(choice.clone())
                    }
                    _ => selected.clone(),
                };
                let toggle_target = id.clone();
                let select_target = id.clone();
                let expanded = !*disabled && state.open_selects.contains(id);
                let placeholder = if placeholder.is_empty() {
                    Arc::from("Select...")
                } else {
                    placeholder.clone()
                };
                let select = Select::new()
                    .choices(
                        options
                            .iter()
                            .map(|opt| Choice::new(opt.clone(), opt.clone())),
                    )
                    .selected_id(effective.map(ItemId::from))
                    .placeholder(placeholder)
                    .expanded(expanded)
                    .disabled(*disabled)
                    .on_toggle(link.callback(move |open| BridgeMsg::SelectToggle {
                        id: toggle_target.clone(),
                        open,
                    }))
                    .on_select(link.callback(move |e: SelectEvent| {
                        BridgeMsg::Peer(Event::Select {
                            id: select_target.clone(),
                            value: e.label.to_string(),
                        })
                    }));
                control(select, id, label, opts.surface)
            }
            Self::Radio {
                id,
                label,
                options,
                selected,
                horizontal,
                disabled,
            } => {
                let effective = match local_value(id) {
                    Some(LocalValue::Choice(choice)) if options.contains(choice) => {
                        Some(choice.clone())
                    }
                    _ => selected.clone(),
                };
                let focus_key = match opts.surface {
                    Some(surface) => format!("{}/{id}:active", surface),
                    None => format!("{id}:active"),
                };
                let target = id.clone();
                let radio = Radio::choices(
                    options
                        .iter()
                        .map(|opt| Choice::new(opt.clone(), opt.clone())),
                )
                .selected_id(effective.map(ItemId::from))
                .focus_key(focus_key)
                .layout(if *horizontal {
                    RadioLayout::Horizontal
                } else {
                    RadioLayout::Vertical
                })
                .disabled(*disabled)
                .on_select(link.callback(move |e: RadioEvent| {
                    BridgeMsg::Peer(Event::Select {
                        id: target.clone(),
                        value: e.label.to_string(),
                    })
                }));
                control(radio, id, label, opts.surface)
            }
        }
    }
}

fn control(
    widget: impl Into<Element>,
    id: &Arc<str>,
    label: &Arc<str>,
    surface: Option<&str>,
) -> Element {
    let scoped: Arc<str> = match surface {
        Some(surface) => Arc::from(scoped_automation_id(surface, id)),
        None => id.clone(),
    };
    let mut element = widget
        .into()
        .key(scoped.clone())
        .semantic_name(label.clone());
    if let Ok(aid) = AutomationId::try_new(scoped) {
        element = element.automation_id(aid);
    }
    element
}
