//! Numeric labels share precision, missing-value and overflow behavior.
use crate::{Element, layout::hash::LayoutHash};
use std::hash::{Hash, Hasher};

/// Carry the resolved precision internally so existing public struct literals
/// for Slider and ProgressBar keep working.
#[derive(Clone)]
pub(crate) struct Numeric<T> {
    pub widget: T,
    pub format: NumberFormat,
}
impl<T> std::ops::Deref for Numeric<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.widget
    }
}
impl<T: LayoutHash> LayoutHash for Numeric<T> {
    fn layout_hash(
        &self,
        hasher: &mut impl Hasher,
        recurse: &dyn Fn(&Element) -> Option<u64>,
    ) -> Option<()> {
        self.format.hash(hasher);
        self.widget.layout_hash(hasher, recurse)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct NumberFormat(u8);

impl NumberFormat {
    pub(crate) fn fixed(precision: u8) -> Self {
        Self(precision.min(15))
    }

    /// Ignore floating-point noise around a decimal step, such as 0.1 + 0.2.
    pub(crate) fn for_steps(minimum: u8, steps: impl IntoIterator<Item = f64>) -> Self {
        let mut precision = minimum;
        for mut step in steps.into_iter().filter(|s| s.is_finite() && *s != 0.0) {
            for digits in 0..=15 {
                if digits == 15
                    || (step.round() != 0.0 && (step - step.round()).abs() <= 1e-10 * step.abs())
                {
                    precision = precision.max(digits);
                    break;
                }
                step *= 10.0;
            }
        }
        Self::fixed(precision)
    }

    pub(crate) fn text(self, value: f64) -> String {
        if !value.is_finite() {
            return "—".into();
        }
        let digits = usize::from(self.0);
        format!("{value:.digits$}")
    }

    pub(crate) fn slot(self, min: f64, max: f64) -> u16 {
        self.text(min).len().max(self.text(max).len()) as u16
    }

    pub(crate) fn fit(self, value: f64, width: u16) -> String {
        let width = usize::from(width);
        let text = self.text(value);
        let text = if text.chars().count() > width {
            "…"
        } else {
            &text
        };
        format!("{text:>width$}")
    }

    pub(crate) fn percentage_width(self) -> usize {
        if self.0 == 0 {
            4
        } else {
            5 + usize::from(self.0)
        }
    }

    pub(crate) fn percentage(self, progress: f64) -> String {
        let value = progress * 100.0;
        // Preserve the established whole-percent rounding at exact halves.
        let value = if self.0 == 0 { value.round() } else { value };
        format!("{}%", self.fit(value, self.percentage_width() as u16 - 1))
    }
}

/// Map a finite value onto a possibly reversed domain. Halve the inputs
/// before subtraction when a domain spans both ends of the f64 range.
pub(crate) fn normalize(value: f64, min: f64, max: f64) -> f64 {
    let span = max - min;
    if span == 0.0 {
        return 0.0;
    }
    let fraction = if span.is_infinite() {
        (value * 0.5 - min * 0.5) / (max * 0.5 - min * 0.5)
    } else {
        (value - min) / span
    };
    fraction.clamp(0.0, 1.0)
}
