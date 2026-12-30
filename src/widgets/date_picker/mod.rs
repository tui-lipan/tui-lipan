//! Date picker widget.

mod navigation;
mod range;
pub use range::{DateRangeEvent, DateRangePicker};
mod types;
mod utils;

pub use types::*;
pub(crate) use utils::*;

use crate::callback::{Callback, KeyHandler};
use crate::core::element::{Element, IntoElement};
use crate::core::event::MouseEvent;
use crate::style::{BorderStyle, Length, Padding, Style, StyleSlot};
use crate::widgets::{BorderLabels, Button, Center, Frame, FrameLabel, HStack, Text, VStack};
use crate::{Overflow, SemanticRole};
use navigation::Limits;
use std::rc::Rc;
use std::sync::Arc;
use unicode_width::UnicodeWidthStr;

type DayButton = Rc<dyn Fn(DateEvent, Button) -> Button>;

/// A simple calendar-based date selection widget.
///
/// Keyboard model (WAI-ARIA grid / roving tabindex):
/// - The selected day is the sole tab stop and focus entry. When it is disabled,
///   focus enters at the nearest selectable day in the month.
/// - Other in-month days stay mouse-activatable but are not focusable, so Tab
///   cannot walk cell-by-cell.
/// - Left/Right move ±1 day, Up/Down ±7 days (emitting [`DateEvent`] via
///   `on_select`, including across month boundaries).
/// - PageUp / PageDown move to the previous / next month with the day clamped
///   to that month's length and adjusted to the nearest enabled day.
/// - Home / End go to the first / last day of the **month** (a picker-oriented
///   variant of the ARIA grid pattern, which uses week bounds).
#[derive(Clone)]
pub struct DatePicker {
    locale: CalendarLocale,
    weekday_width: Option<u16>,
    limits: Limits,
    day_button: Option<DayButton>,
    interval: Option<(DateEvent, DateEvent, Style)>,
    pub(crate) year: i32,
    pub(crate) month: u32,
    pub(crate) day: u32,
    pub(crate) title: Option<Arc<str>>,
    pub(crate) title_style: Style,
    pub(crate) style: Style,
    pub(crate) header_style: Style,
    pub(crate) weekday_style: Style,
    pub(crate) day_style: Style,
    pub(crate) day_hover_style: StyleSlot,
    pub(crate) selected_style: Style,
    pub(crate) outside_month_style: Style,
    pub(crate) nav_style: Style,
    pub(crate) nav_hover_style: StyleSlot,
    pub(crate) nav_disabled_style: Style,
    pub(crate) show_outside_days: bool,
    pub(crate) border: bool,
    pub(crate) border_style: BorderStyle,
    pub(crate) padding: Padding,
    pub(crate) width: Length,
    pub(crate) height: Length,
    pub(crate) disabled: bool,
    pub(crate) disabled_style: Style,
    pub(crate) focusable: bool,
    pub(crate) tab_stop: bool,
    pub(crate) focus_key: Option<Arc<str>>,
    pub(crate) on_focus: Option<Callback<DateEvent>>,
    pub(crate) on_blur: Option<Callback<DateEvent>>,
    pub(crate) on_select: Option<Callback<DateEvent>>,
    pub(crate) on_prev_month: Option<Callback<()>>,
    pub(crate) on_next_month: Option<Callback<()>>,
    pub(crate) on_key: Option<KeyHandler>,
}

fn derived_focus_key(title: Option<&str>) -> Arc<str> {
    match title {
        Some(title) if !title.is_empty() => Arc::from(format!("__tui_lipan_datepicker:{title}")),
        _ => Arc::from("__tui_lipan_datepicker"),
    }
}

impl DatePicker {
    /// Create a new date picker.
    pub fn new() -> Self {
        Self {
            locale: CalendarLocale::default(),
            weekday_width: None,
            limits: Limits::default(),
            day_button: None,
            interval: None,
            year: 2024,
            month: 1,
            day: 1,
            title: Some("Select Date".into()),
            title_style: Style::default(),
            style: Style::default(),
            header_style: Style::default(),
            weekday_style: Style::default(),
            day_style: Style::default(),
            day_hover_style: StyleSlot::Inherit,
            selected_style: Style::default(),
            outside_month_style: Style::default(),
            nav_style: Style::default(),
            nav_hover_style: StyleSlot::Inherit,
            nav_disabled_style: Style::default(),
            show_outside_days: false,
            border: false,
            border_style: BorderStyle::Rounded,
            padding: Padding::default(),
            width: Length::Auto,
            height: Length::Auto,
            disabled: false,
            disabled_style: Style::default(),
            focusable: true,
            tab_stop: true,
            focus_key: None,
            on_focus: None,
            on_blur: None,
            on_select: None,
            on_prev_month: None,
            on_next_month: None,
            on_key: None,
        }
    }

    /// Set the selected date and displayed month.
    pub fn date(mut self, date: DateEvent) -> Self {
        self.year = date.year;
        self.month = date.month;
        self.day = date.day;
        self
    }

    /// Set month, weekday and navigation labels and week start.
    pub fn locale(mut self, locale: CalendarLocale) -> Self {
        self.locale = locale;
        self
    }

    /// Set the first column of the week, overriding the current locale.
    pub fn week_start(mut self, start: Weekday) -> Self {
        self.locale.start = start;
        self
    }

    /// Set a uniform weekday cell width of at least two columns.
    /// Defaults to the widest weekday label, limited by an explicit pixel width.
    pub fn weekday_width(mut self, cells: u16) -> Self {
        self.weekday_width = Some(cells.max(2));
        self
    }

    /// Earliest selectable day, inclusive.
    pub fn min_date(mut self, min: DateEvent) -> Self {
        self.limits.min = Some(min);
        self
    }

    /// Latest selectable day, inclusive.
    pub fn max_date(mut self, max: DateEvent) -> Self {
        self.limits.max = Some(max);
        self
    }

    /// Prevent selection by click or keyboard where the predicate returns true.
    pub fn disabled_day(mut self, predicate: impl Fn(DateEvent) -> bool + 'static) -> Self {
        self.limits.disabled = Some(Rc::new(predicate));
        self
    }

    /// Customize an in-month button before the calendar assigns its interaction and dimensions.
    pub fn day_button(mut self, customize: impl Fn(DateEvent, Button) -> Button + 'static) -> Self {
        self.day_button = Some(Rc::new(customize));
        self
    }

    /// Set the year.
    pub fn year(mut self, year: i32) -> Self {
        self.year = year;
        self
    }

    /// Set the month.
    pub fn month(mut self, month: u32) -> Self {
        self.month = month;
        self
    }

    /// Set the day.
    pub fn day(mut self, day: u32) -> Self {
        self.day = day;
        self
    }

    /// Set the title (None disables the title).
    pub fn title(mut self, title: Option<impl Into<Arc<str>>>) -> Self {
        self.title = title.map(Into::into);
        self
    }

    /// Set title style.
    pub fn title_style(mut self, style: Style) -> Self {
        self.title_style = style;
        self
    }

    /// Set base style.
    pub fn style(mut self, style: Style) -> Self {
        self.style = style;
        self
    }

    /// Set header style.
    pub fn header_style(mut self, style: Style) -> Self {
        self.header_style = style;
        self
    }

    /// Set weekday label style.
    pub fn weekday_style(mut self, style: Style) -> Self {
        self.weekday_style = style;
        self
    }

    /// Set day style.
    pub fn day_style(mut self, style: Style) -> Self {
        self.day_style = style;
        self
    }

    /// Set day hover style.
    pub fn day_hover_style(mut self, style: Style) -> Self {
        self.day_hover_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the themed day hover style.
    pub fn extend_day_hover_style(mut self, style: Style) -> Self {
        self.day_hover_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit the themed day hover style.
    pub fn inherit_day_hover_style(mut self) -> Self {
        self.day_hover_style = StyleSlot::Inherit;
        self
    }

    /// Set day hover style slot directly for composite forwarding.
    pub fn day_hover_style_slot(mut self, slot: StyleSlot) -> Self {
        self.day_hover_style = slot;
        self
    }

    /// Set selected day style.
    pub fn selected_style(mut self, style: Style) -> Self {
        self.selected_style = style;
        self
    }

    /// Set outside-month day style.
    pub fn outside_month_style(mut self, style: Style) -> Self {
        self.outside_month_style = style;
        self
    }

    /// Set navigation button style.
    pub fn nav_style(mut self, style: Style) -> Self {
        self.nav_style = style;
        self
    }

    /// Set navigation button hover style.
    pub fn nav_hover_style(mut self, style: Style) -> Self {
        self.nav_hover_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the themed navigation button hover style.
    pub fn extend_nav_hover_style(mut self, style: Style) -> Self {
        self.nav_hover_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit the themed navigation button hover style.
    pub fn inherit_nav_hover_style(mut self) -> Self {
        self.nav_hover_style = StyleSlot::Inherit;
        self
    }

    /// Set navigation button hover style slot directly for composite forwarding.
    pub fn nav_hover_style_slot(mut self, slot: StyleSlot) -> Self {
        self.nav_hover_style = slot;
        self
    }

    /// Set navigation button disabled style.
    pub fn nav_disabled_style(mut self, style: Style) -> Self {
        self.nav_disabled_style = style;
        self
    }

    /// Toggle rendering days from adjacent months.
    pub fn show_outside_days(mut self, show: bool) -> Self {
        self.show_outside_days = show;
        self
    }

    /// Draw a border.
    pub fn border(mut self, border: bool) -> Self {
        self.border = border;
        self
    }

    /// Set border style.
    pub fn border_style(mut self, border_style: BorderStyle) -> Self {
        self.border_style = border_style;
        self
    }

    /// Set padding.
    pub fn padding(mut self, padding: impl Into<Padding>) -> Self {
        self.padding = padding.into();
        self
    }

    /// Set width.
    pub fn width(mut self, width: Length) -> Self {
        self.width = width;
        self
    }

    /// Set height.
    pub fn height(mut self, height: Length) -> Self {
        self.height = height;
        self
    }

    /// Set disabled state.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Set disabled style.
    pub fn disabled_style(mut self, style: Style) -> Self {
        self.disabled_style = style;
        self
    }

    /// Control whether the selected day cell is focusable.
    pub fn focusable(mut self, focusable: bool) -> Self {
        self.focusable = focusable;
        self
    }

    /// Control whether the selected day participates in tab traversal.
    ///
    /// Non-selected days are never tab stops (roving focus).
    pub fn tab_stop(mut self, tab_stop: bool) -> Self {
        self.tab_stop = tab_stop;
        self
    }

    /// Key applied to the selected day so focus follows arrow-driven selection.
    ///
    /// When omitted, the key is derived from `title` when set (so distinct titled
    /// pickers do not collide), otherwise a shared default. The key must stay
    /// stable across month changes — do not encode year/month. Override when
    /// two untitled pickers share a tree (or to give the picker an app-owned key).
    pub fn focus_key(mut self, key: impl Into<Arc<str>>) -> Self {
        self.focus_key = Some(key.into());
        self
    }

    /// Set the callback fired when the selected day cell gains focus.
    pub fn on_focus(mut self, cb: Callback<DateEvent>) -> Self {
        self.on_focus = Some(cb);
        self
    }

    /// Set the callback fired when the selected day cell loses focus.
    pub fn on_blur(mut self, cb: Callback<DateEvent>) -> Self {
        self.on_blur = Some(cb);
        self
    }

    /// Set day selection callback.
    pub fn on_select(mut self, cb: Callback<DateEvent>) -> Self {
        self.on_select = Some(cb);
        self
    }

    /// Set previous-month callback.
    pub fn on_prev_month(mut self, cb: Callback<()>) -> Self {
        self.on_prev_month = Some(cb);
        self
    }

    /// Set next-month callback.
    pub fn on_next_month(mut self, cb: Callback<()>) -> Self {
        self.on_next_month = Some(cb);
        self
    }

    /// Set focused key handler on the selected day (runs before built-in arrows).
    pub fn on_key(mut self, handler: KeyHandler) -> Self {
        self.on_key = Some(handler);
        self
    }
}

impl Default for DatePicker {
    fn default() -> Self {
        Self::new()
    }
}

impl DatePicker {
    fn nav(&self, date: DateEvent, forward: bool) -> Element {
        let (label, name, callback) = if forward {
            ("▶", self.locale.next.clone(), self.on_next_month.clone())
        } else {
            (
                "◀",
                self.locale.previous.clone(),
                self.on_prev_month.clone(),
            )
        };
        let mut button = Button::filled(label)
            .padding(0)
            .style(self.nav_style)
            .hover_style_slot(self.nav_hover_style)
            .width(Length::Px(2))
            .focusable(false)
            .tab_stop(false)
            .disabled_style(self.nav_disabled_style);
        match (
            self.limits.page(date, forward),
            callback,
            self.on_select.clone(),
        ) {
            (Some(_), Some(cb), _) if !self.disabled => {
                button = button.on_click(Callback::new(move |_| cb.emit(())));
            }
            (Some(target), None, Some(cb)) if !self.disabled => {
                button = button.on_click(Callback::new(move |_| cb.emit(target)));
            }
            _ => button = button.disabled(true),
        }
        Element::from(button).semantic_name(name)
    }

    fn cell(
        &self,
        date: DateEvent,
        selected: DateEvent,
        active: Option<DateEvent>,
        width: u16,
        focus_key: &Arc<str>,
    ) -> Element {
        let is_selected = date == selected;
        let enabled = !self.disabled && self.on_select.is_some() && self.limits.allows(date);
        let focused_cell = enabled && Some(date) == active;
        let style = if is_selected {
            self.selected_style
        } else if let Some((start, end, style)) = self.interval
            && (start..=end).contains(&date)
        {
            style
        } else {
            self.day_style
        };
        let mut button = Button::filled(format!("{:>2}", date.day))
            .padding(0)
            .style(style)
            .hover_style_slot(self.day_hover_style);
        if let Some(customize) = &self.day_button {
            button = customize(date, button);
        }
        button = button
            .width(Length::Px(width))
            .disabled(!enabled)
            .focusable(self.focusable && focused_cell)
            .tab_stop(self.tab_stop && focused_cell);
        if !enabled {
            button = button.disabled_style(if self.disabled || self.on_select.is_some() {
                self.disabled_style
            } else {
                style
            });
        } else if let Some(cb) = self.on_select.clone() {
            button = button.on_click(Callback::new(move |_: MouseEvent| cb.emit(date)));
        }
        let mut cell: Element = if focused_cell {
            if let Some(cb) = self.on_focus.clone() {
                button = button.on_focus(Callback::new(move |_| cb.emit(date)));
            }
            if let Some(cb) = self.on_blur.clone() {
                button = button.on_blur(Callback::new(move |_| cb.emit(date)));
            }
            let on_key = self.on_key.clone();
            let select = self.on_select.clone();
            let limits = self.limits.clone();
            button
                .on_key(KeyHandler::new(move |key| {
                    if on_key.as_ref().is_some_and(|cb| cb.handle(key)) {
                        return true;
                    }
                    let Some(target) = limits.navigate(date, key) else {
                        return false;
                    };
                    if let (Some(target), Some(cb)) = (target, &select) {
                        cb.emit(target);
                    }
                    true
                }))
                .key(focus_key.clone())
        } else {
            button.into()
        };
        // The button doubles as the calendar's keyboard cursor.
        cell.focus_cursor = true;
        // The active day takes the focus key, and the node with it, from the last one.
        cell.semantic_item((date.year, date.month, date.day))
            .semantic_name(self.locale.day_label(date))
            .semantic_selected(is_selected)
    }
}

impl From<DatePicker> for Element {
    fn from(picker: DatePicker) -> Self {
        let year = picker.year;
        let month = picker.month.clamp(1, 12);
        let count = days_in_month(year, month);
        let selected = DateEvent {
            year,
            month,
            day: picker.day.clamp(1, count),
        };
        let active = picker.limits.nearest(selected);
        let focus_key = picker
            .focus_key
            .clone()
            .unwrap_or_else(|| derived_focus_key(picker.title.as_deref()));
        let heading = format!("{} {}", picker.locale.months[(month - 1) as usize], year);
        let header = HStack::new()
            .gap(1)
            .height(Length::Px(1))
            .child(picker.nav(selected, false))
            .child(
                Center::new().child(
                    Text::new(heading.clone())
                        .style(picker.header_style)
                        .overflow(Overflow::Ellipsis),
                ),
            )
            .child(picker.nav(selected, true));

        let offset = picker.locale.start as usize;
        let mut weekdays = HStack::new().gap(1).height(Length::Px(1));
        let width = picker
            .locale
            .weekdays
            .iter()
            .map(|name| name.width())
            .max()
            .unwrap_or(2)
            .clamp(2, u16::MAX as usize) as u16;
        let mut width = picker.weekday_width.unwrap_or(width);
        if let Length::Px(total) = picker.width {
            let frame = picker
                .padding
                .horizontal()
                .saturating_add(if picker.border { 2 } else { 0 });
            let available = total.saturating_sub(frame).saturating_sub(6);
            width = width.min((available / 7).max(2));
        }
        for i in 0..7 {
            let label = picker.locale.weekdays[(i + offset) % 7].clone();
            weekdays = weekdays.child(
                Text::new(label)
                    .style(picker.weekday_style)
                    .overflow(Overflow::Ellipsis)
                    .width(Length::Px(width)),
            );
        }

        let first = (weekday(year, month, 1) as usize + 7 - offset) % 7;
        let mut calendar = VStack::new().gap(0).height(Length::Auto);
        for week in 0..6 {
            let mut row = HStack::new().gap(1).height(Length::Px(1));
            for column in 0..7 {
                let delta = week * 7 + column - first as i32;
                let cell = if (0..count as i32).contains(&delta) {
                    let date = DateEvent {
                        year,
                        month,
                        day: delta as u32 + 1,
                    };
                    picker.cell(date, selected, active, width, &focus_key)
                } else {
                    let label = if picker.show_outside_days {
                        let (_, _, day) = shift_day(year, month, 1, delta);
                        format!("{day:>2}")
                    } else {
                        "  ".to_owned()
                    };
                    Text::new(label)
                        .style(picker.outside_month_style)
                        .width(Length::Px(width))
                        .into()
                };
                row = row.child(cell);
            }
            calendar = calendar.child(row);
        }
        let content = VStack::new()
            .gap(1)
            .child(header)
            .child(weekdays)
            .child(calendar);
        let mut frame = Frame::new()
            .border(picker.border)
            .border_style(picker.border_style)
            .padding(picker.padding)
            .style(picker.style)
            .child(content)
            .width(picker.width)
            .height(picker.height);
        let name = picker.title.clone().unwrap_or_else(|| heading.into());
        if let Some(title) = picker.title {
            frame = frame
                .titles(BorderLabels::new().left(FrameLabel::new(title).style(picker.title_style)));
        }
        Element::from(frame)
            .semantic_role(SemanticRole::Group)
            .semantic_default_name(name)
            .semantic_value(picker.locale.day_label(selected))
    }
}
