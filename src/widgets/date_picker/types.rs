//! Date picker types.

use std::sync::{Arc, LazyLock};

/// Date selection event.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub struct DateEvent {
    /// Selected year.
    pub year: i32,
    /// Selected month (1-12).
    pub month: u32,
    /// Selected day (1-31).
    pub day: u32,
}

impl DateEvent {
    /// Construct a Gregorian date, rejecting nonexistent days and months.
    pub fn new(year: i32, month: u32, day: u32) -> Option<Self> {
        ((1..=12).contains(&month) && (1..=super::days_in_month(year, month)).contains(&day))
            .then_some(Self { year, month, day })
    }

    /// The nearest date that exists, for fields set out of range.
    pub(super) fn clamped(self) -> Self {
        let month = self.month.clamp(1, 12);
        Self {
            month,
            day: self.day.clamp(1, super::days_in_month(self.year, month)),
            ..self
        }
    }

    /// The weekday of the selected date.
    pub fn weekday(self) -> Weekday {
        Weekday::ALL[super::weekday(self.year, self.month.clamp(1, 12), self.day) as usize]
    }
}

/// Day of the week for localization and constraints.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Hash)]
pub enum Weekday {
    /// Sunday.
    #[default]
    Sunday,
    /// Monday.
    Monday,
    /// Tuesday.
    Tuesday,
    /// Wednesday.
    Wednesday,
    /// Thursday.
    Thursday,
    /// Friday.
    Friday,
    /// Saturday.
    Saturday,
}

impl Weekday {
    /// In the order expected by the weekday label builder.
    pub const ALL: [Self; 7] = [
        Self::Sunday,
        Self::Monday,
        Self::Tuesday,
        Self::Wednesday,
        Self::Thursday,
        Self::Friday,
        Self::Saturday,
    ];
}

/// Shared labels for a calendar. Supply weekday labels in Sunday-first order.
/// Set the display order independently with the week_start builder.
#[derive(Clone, Debug)]
pub struct CalendarLocale {
    pub(super) months: Arc<[Arc<str>; 12]>,
    pub(super) weekdays: Arc<[Arc<str>; 7]>,
    pub(super) start: Weekday,
    pub(super) previous: Arc<str>,
    pub(super) next: Arc<str>,
}

impl Default for CalendarLocale {
    fn default() -> Self {
        static ENGLISH: LazyLock<CalendarLocale> = LazyLock::new(|| {
            CalendarLocale::new(
                [
                    "January",
                    "February",
                    "March",
                    "April",
                    "May",
                    "June",
                    "July",
                    "August",
                    "September",
                    "October",
                    "November",
                    "December",
                ],
                ["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"],
            )
        });
        ENGLISH.clone()
    }
}

impl CalendarLocale {
    /// Set all month and weekday labels. January and Sunday come first.
    pub fn new(months: [impl Into<Arc<str>>; 12], weekdays: [impl Into<Arc<str>>; 7]) -> Self {
        Self {
            months: Arc::new(months.map(Into::into)),
            weekdays: Arc::new(weekdays.map(Into::into)),
            start: Weekday::Sunday,
            previous: "Previous month".into(),
            next: "Next month".into(),
        }
    }

    /// The accessible label of a day.
    pub(super) fn day_label(&self, date: DateEvent) -> String {
        let month = &self.months[(date.month.clamp(1, 12) - 1) as usize];
        format!("{} {month} {}", date.day, date.year)
    }

    /// Set the first column of the week.
    pub fn week_start(mut self, start: Weekday) -> Self {
        self.start = start;
        self
    }

    /// Localize the accessible names of month-navigation buttons.
    pub fn navigation_labels(
        mut self,
        previous: impl Into<Arc<str>>,
        next: impl Into<Arc<str>>,
    ) -> Self {
        self.previous = previous.into();
        self.next = next.into();
        self
    }
}
