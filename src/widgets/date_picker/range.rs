use super::{DateEvent, DatePicker};
use crate::{Callback, Element, HStack, Length, SemanticRole, Style, VStack};
use std::sync::Arc;

/// Proposed inclusive interval. Bounds and disabled-day rules apply to both endpoints.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub struct DateRangeEvent {
    /// Earlier or equal day.
    pub start: DateEvent,
    /// Later or equal day.
    pub end: DateEvent,
}

/// Two linked calendars with independently focusable endpoints.
/// Supply the same calendar template for localization, limits and day customization.
#[derive(Clone)]
pub struct DateRangePicker {
    start: DateEvent,
    end: DateEvent,
    start_label: Arc<str>,
    end_label: Arc<str>,
    template: DatePicker,
    interval: Style,
    stacked: bool,
    gap: u16,
    action: Option<Callback<DateRangeEvent>>,
}

impl Default for DateRangePicker {
    fn default() -> Self {
        let start = DateEvent {
            year: 2024,
            month: 1,
            day: 1,
        };
        Self {
            start,
            end: start,
            start_label: "Start".into(),
            end_label: "End".into(),
            template: DatePicker::new().border(true),
            interval: Style::new().underline(),
            stacked: false,
            gap: 1,
            action: None,
        }
    }
}

impl DateRangePicker {
    /// Start with two side-by-side calendars.
    pub fn new() -> Self {
        Self::default()
    }

    /// Set the start endpoint.
    pub fn start(mut self, date: DateEvent) -> Self {
        self.start = date;
        self
    }

    /// Set the end endpoint.
    pub fn end(mut self, date: DateEvent) -> Self {
        self.end = date;
        self
    }

    /// Customize the shared calendar. The range owns date, title, selection and navigation.
    /// The template's focus key becomes a prefix for the endpoint keys.
    pub fn calendar(mut self, picker: DatePicker) -> Self {
        self.template = picker;
        self
    }

    /// Localize the two titles.
    pub fn labels(mut self, start: impl Into<Arc<str>>, end: impl Into<Arc<str>>) -> Self {
        self.start_label = start.into();
        self.end_label = end.into();
        self
    }

    /// Style the interval between endpoints on both calendars.
    pub fn range_style(mut self, style: Style) -> Self {
        self.interval = style;
        self
    }

    /// Stack the calendars vertically on narrow screens.
    pub fn stacked(mut self, stacked: bool) -> Self {
        self.stacked = stacked;
        self
    }

    /// Set the space between calendars.
    pub fn gap(mut self, gap: u16) -> Self {
        self.gap = gap;
        self
    }

    /// Receive proposed valid intervals. Apply both dates to keep the control current.
    pub fn on_change(mut self, cb: Callback<DateRangeEvent>) -> Self {
        self.action = Some(cb);
        self
    }

    fn endpoint(&self, first: bool) -> DatePicker {
        let mut picker = self.template.clone();
        let start = self.start;
        let end = self.end;
        let prefix = self
            .template
            .focus_key
            .as_deref()
            .unwrap_or("__tui_lipan_range");
        let (date, label, key) = if first {
            picker.limits.max = Some(picker.limits.max.map_or(end, |bound| bound.min(end)));
            (start, self.start_label.clone(), "start")
        } else {
            picker.limits.min = Some(picker.limits.min.map_or(start, |bound| bound.max(start)));
            (end, self.end_label.clone(), "end")
        };
        picker.interval = Some((start, end, self.interval));
        picker.on_next_month = None;
        picker.on_prev_month = None;
        picker.on_select = self.action.clone().map(|cb| {
            let limits = self.template.limits.clone();
            Callback::new(move |picked| {
                let (start, end) = if first {
                    (picked, end)
                } else {
                    (start, picked)
                };
                if start <= end && limits.allows(start) && limits.allows(end) {
                    cb.emit(DateRangeEvent { start, end });
                }
            })
        });
        picker
            .date(date)
            .title(Some(label))
            .focus_key(format!("{prefix}:{key}"))
    }
}

impl From<DateRangePicker> for Element {
    fn from(range: DateRangePicker) -> Self {
        let locale = &range.template.locale;
        let label = |date: DateEvent| locale.day_label(date.clamped());
        let value = format!("{} – {}", label(range.start), label(range.end));
        let start = range.endpoint(true);
        let end = range.endpoint(false);
        let group: Element = if range.stacked {
            VStack::new()
                .gap(range.gap)
                .height(Length::Auto)
                .width(Length::Auto)
                .child(start)
                .child(end)
                .into()
        } else {
            HStack::new()
                .gap(range.gap)
                .height(Length::Auto)
                .width(Length::Auto)
                .child(start)
                .child(end)
                .into()
        };
        group
            .semantic_role(SemanticRole::Group)
            .semantic_default_name(format!("{} – {}", range.start_label, range.end_label))
            .semantic_value(value)
    }
}
