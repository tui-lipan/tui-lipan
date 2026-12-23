use crate::{
    Button, Callback, Element, HStack, IntoElement, KeyCode, KeyEvent, KeyHandler, Length,
    SemanticRole, Style,
};
use std::rc::Rc;
use std::sync::Arc;

/// Wall-clock time within a day at minute resolution, independent of any time zone.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TimeOfDay(u16);

impl TimeOfDay {
    /// Construct a valid 24-hour time.
    pub fn new(hour: u8, minute: u8) -> Option<Self> {
        (hour < 24 && minute < 60).then(|| Self(u16::from(hour) * 60 + u16::from(minute)))
    }

    /// Hours since midnight, from 0 to 23.
    pub fn hour(self) -> u8 {
        (self.0 / 60) as u8
    }

    /// Minutes within the hour, from 0 to 59.
    pub fn minute(self) -> u8 {
        (self.0 % 60) as u8
    }
}

impl std::fmt::Display for TimeOfDay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:02}:{:02}", self.hour(), self.minute())
    }
}

/// A controlled, single-tab-stop time selector with minute and hour stepping.
#[derive(Clone)]
pub struct TimePicker {
    value: TimeOfDay,
    min: TimeOfDay,
    max: TimeOfDay,
    step: u16,
    disabled_time: Option<Rc<dyn Fn(TimeOfDay) -> bool>>,
    formatter: Option<Rc<dyn Fn(TimeOfDay) -> String>>,
    prev_label: Arc<str>,
    next_label: Arc<str>,
    value_label: Arc<str>,
    button: Button,
    earlier: Button,
    later: Button,
    key: Option<Arc<str>>,
    on_change: Option<Callback<TimeOfDay>>,
}

impl Default for TimePicker {
    fn default() -> Self {
        Self {
            value: TimeOfDay::default(),
            min: TimeOfDay(0),
            max: TimeOfDay(1439),
            step: 1,
            disabled_time: None,
            formatter: None,
            prev_label: "Earlier".into(),
            next_label: "Later".into(),
            value_label: "Time".into(),
            button: Button::filled(""),
            earlier: Button::filled("−"),
            later: Button::filled("+"),
            key: None,
            on_change: None,
        }
    }
}

impl TimePicker {
    /// Create a 24-hour picker at midnight.
    pub fn new() -> Self {
        Self::default()
    }

    /// Set the controlled time.
    pub fn value(mut self, value: TimeOfDay) -> Self {
        self.value = value;
        self
    }

    /// Set the first allowed minute.
    pub fn min(mut self, value: TimeOfDay) -> Self {
        self.min = value;
        self
    }

    /// Set the last allowed minute.
    pub fn max(mut self, value: TimeOfDay) -> Self {
        self.max = value;
        self
    }

    /// Set minute increment for arrows and buttons. A zero increment becomes one.
    pub fn step(mut self, minutes: u16) -> Self {
        self.step = minutes.max(1);
        self
    }

    /// Exclude specific times. Arrows skip excluded steps.
    pub fn disabled_time(mut self, predicate: impl Fn(TimeOfDay) -> bool + 'static) -> Self {
        self.disabled_time = Some(Rc::new(predicate));
        self
    }

    /// Format the time for display and accessibility, for example in a 12-hour clock.
    pub fn formatter(mut self, format: impl Fn(TimeOfDay) -> String + 'static) -> Self {
        self.formatter = Some(Rc::new(format));
        self
    }

    /// Set accessible names for the time, decrement and increment.
    pub fn labels(
        mut self,
        time: impl Into<Arc<str>>,
        earlier: impl Into<Arc<str>>,
        later: impl Into<Arc<str>>,
    ) -> Self {
        self.value_label = time.into();
        self.prev_label = earlier.into();
        self.next_label = later.into();
        self
    }

    /// Set the central button template. Its label comes from the time formatter.
    pub fn button(mut self, button: Button) -> Self {
        self.button = button;
        self
    }

    /// Set the two navigation button templates. The picker supplies click handling and focus.
    pub fn nav_buttons(mut self, earlier: Button, later: Button) -> Self {
        self.earlier = earlier;
        self.later = later;
        self
    }

    /// Set the time button style.
    pub fn style(mut self, style: Style) -> Self {
        self.button.style = style;
        self
    }

    /// Set decrement and increment button style.
    pub fn nav_style(mut self, style: Style) -> Self {
        self.earlier.style = style;
        self.later.style = style;
        self
    }

    /// Disable interaction.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.button.disabled = disabled;
        self
    }

    /// Set disabled styles on all three buttons.
    pub fn disabled_style(mut self, style: Style) -> Self {
        self.earlier.disabled_style = style;
        self.later.disabled_style = style;
        self.button.disabled_style = style;
        self
    }

    /// Set focus eligibility.
    pub fn focusable(mut self, focusable: bool) -> Self {
        self.button.focusable = focusable;
        self
    }

    /// Set Tab traversal eligibility.
    pub fn tab_stop(mut self, tab_stop: bool) -> Self {
        self.button.tab_stop = tab_stop;
        self
    }

    /// Set the key of the time button.
    pub fn focus_key(mut self, key: impl Into<Arc<str>>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// Intercept keys before navigation.
    pub fn on_key(mut self, handler: KeyHandler) -> Self {
        self.button.on_key = Some(handler);
        self
    }

    /// Receive proposed valid times.
    pub fn on_change(mut self, callback: Callback<TimeOfDay>) -> Self {
        self.on_change = Some(callback);
        self
    }

    /// Run when the time button gains focus.
    pub fn on_focus(mut self, callback: Callback<()>) -> Self {
        self.button.on_focus = Some(callback);
        self
    }

    /// Run when the time button loses focus.
    pub fn on_blur(mut self, callback: Callback<()>) -> Self {
        self.button.on_blur = Some(callback);
        self
    }

    fn find(&self, mut minute: i32, delta: i32) -> Option<TimeOfDay> {
        while (0..1440).contains(&minute) {
            if (delta > 0 && minute > i32::from(self.max.0))
                || (delta < 0 && minute < i32::from(self.min.0))
            {
                break;
            }
            let time = TimeOfDay(minute as u16);
            if time >= self.min
                && time <= self.max
                && self.disabled_time.as_ref().is_none_or(|skip| !skip(time))
            {
                return Some(time);
            }
            minute += delta;
        }
        None
    }

    fn step_by(&self, delta: i32) -> Option<TimeOfDay> {
        self.find(i32::from(self.value.0) + delta, delta)
    }

    fn navigate(&self, key: KeyEvent) -> bool {
        if self.button.on_key.as_ref().is_some_and(|cb| cb.handle(key)) {
            return true;
        }
        if !key.mods.is_empty() {
            return false;
        }
        let target = match key.code {
            KeyCode::Left | KeyCode::Down => self.step_by(-i32::from(self.step)),
            KeyCode::Right | KeyCode::Up => self.step_by(i32::from(self.step)),
            KeyCode::PageUp => self.step_by(60),
            KeyCode::PageDown => self.step_by(-60),
            KeyCode::Home => self.find(i32::from(self.min.0), 1),
            KeyCode::End => self.find(i32::from(self.max.0), -1),
            _ => return false,
        };
        if let (Some(next), Some(cb)) = (target, &self.on_change)
            && next != self.value
        {
            cb.emit(next);
        }
        true
    }

    fn nav(&self, forward: bool) -> Element {
        let (template, name, delta) = if forward {
            (&self.later, self.next_label.clone(), i32::from(self.step))
        } else {
            (
                &self.earlier,
                self.prev_label.clone(),
                -i32::from(self.step),
            )
        };
        let mut button = template.clone().focusable(false).tab_stop(false);
        if !self.button.disabled
            && !button.disabled
            && let (Some(next), Some(cb)) = (self.step_by(delta), self.on_change.clone())
        {
            button = button.on_click(Callback::new(move |_| cb.emit(next)));
        } else {
            button = button.disabled(true);
        }
        Element::from(button).semantic_name(name)
    }
}

impl From<TimePicker> for Element {
    fn from(picker: TimePicker) -> Self {
        let display = picker
            .formatter
            .as_ref()
            .map_or_else(|| picker.value.to_string(), |format| format(picker.value));
        let name = format!("{} {}", picker.value_label, display);
        let mut button = picker.button.clone();
        let value: Arc<str> = display.into();
        button.label = value.clone();
        button.disabled |= picker.on_change.is_none();
        let keys = picker.clone();
        button = button.on_key(KeyHandler::new(move |key| keys.navigate(key)));
        let button = match picker.key.clone() {
            Some(key) => button.key(key),
            None => button.into(),
        };
        let row = HStack::new()
            .gap(1)
            .width(Length::Auto)
            .height(Length::Auto)
            .child(picker.nav(false))
            .child(button.semantic_name(name))
            .child(picker.nav(true));
        Element::from(row)
            .semantic_role(SemanticRole::Group)
            .semantic_default_name(picker.value_label)
            .semantic_value(value)
    }
}
