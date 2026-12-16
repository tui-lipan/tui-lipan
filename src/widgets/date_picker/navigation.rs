use super::{DateEvent, days_in_month, next_month, prev_month, shift_day};
use crate::{KeyCode, KeyEvent};
use std::rc::Rc;

#[derive(Clone, Default)]
pub(super) struct Limits {
    pub min: Option<DateEvent>,
    pub max: Option<DateEvent>,
    pub disabled: Option<Rc<dyn Fn(DateEvent) -> bool>>,
}

impl Limits {
    pub fn allows(&self, date: DateEvent) -> bool {
        self.min.is_none_or(|bound| date >= bound)
            && self.max.is_none_or(|bound| date <= bound)
            && self
                .disabled
                .as_ref()
                .is_none_or(|disabled| !disabled(date))
    }

    pub fn nearest(&self, date: DateEvent) -> Option<DateEvent> {
        if self.allows(date) {
            return Some(date);
        }
        (1..=days_in_month(date.year, date.month))
            .map(|day| DateEvent { day, ..date })
            .filter(|&day| self.allows(day))
            .min_by_key(|day| day.day.abs_diff(date.day))
    }

    pub fn page(&self, date: DateEvent, forward: bool) -> Option<DateEvent> {
        let (year, month) = if forward {
            next_month(date.year, date.month)
        } else {
            prev_month(date.year, date.month)
        };
        let next = DateEvent {
            year,
            month,
            day: date.day.min(days_in_month(year, month)),
        };
        if (next > date) != forward {
            return None;
        }
        self.nearest(next)
    }

    fn arrow(&self, date: DateEvent, delta: i32) -> Option<DateEvent> {
        // Bound predicate work even for a calendar with no enabled dates.
        // Look up to one more month in the direction of travel.
        for extra in 0..=31 {
            let (year, month, day) = shift_day(
                date.year,
                date.month,
                date.day,
                delta + extra * delta.signum(),
            );
            let next = DateEvent { year, month, day };
            if (next > date) != (delta > 0) {
                return None;
            }
            if self.allows(next) {
                return Some(next);
            }
        }
        None
    }

    pub fn navigate(&self, date: DateEvent, key: KeyEvent) -> Option<Option<DateEvent>> {
        if key.mods.ctrl || key.mods.alt || key.mods.super_key {
            return None;
        }
        Some(match key.code {
            KeyCode::Left => self.arrow(date, -1),
            KeyCode::Right => self.arrow(date, 1),
            KeyCode::Up => self.arrow(date, -7),
            KeyCode::Down => self.arrow(date, 7),
            KeyCode::PageUp => self.page(date, false),
            KeyCode::PageDown => self.page(date, true),
            KeyCode::Home => self.nearest(DateEvent { day: 1, ..date }),
            KeyCode::End => self.nearest(DateEvent {
                day: days_in_month(date.year, date.month),
                ..date
            }),
            _ => return None,
        })
    }
}
