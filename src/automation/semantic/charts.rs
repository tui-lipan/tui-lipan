//! Short summaries of numeric displays, built only when the tree is projected.
use crate::core::node::NodeKind;
use crate::widgets::internal::{ChartNode, HeatmapNode, SparklineNode};
use std::fmt::Write;
use std::sync::Arc;

/// Series or thresholds spelled out before the rest are only counted.
const LISTED: usize = 8;

pub(super) fn summary(kind: &NodeKind) -> Option<String> {
    match kind {
        NodeKind::Chart(chart) => Some(chart_summary(chart)),
        NodeKind::Sparkline(spark) => Some(sparkline_summary(spark)),
        NodeKind::Heatmap(heatmap) => Some(heatmap_summary(heatmap)),
        _ => None,
    }
}

/// A readable number: the widget's own precision, or six significant digits.
fn number(value: f64, precision: Option<u8>) -> String {
    let magnitude = value.abs();
    // Fixed digits round a tiny value to zero, as the widget paints it.
    let tiny = value != 0.0 && magnitude < 1e-6 && precision.is_none();
    if tiny || magnitude >= 1e15 {
        return format!("{value:.3e}");
    }
    let digits = precision.map_or_else(
        || (5 - magnitude.max(1e-6).log10().floor() as i32).max(0) as usize,
        usize::from,
    );
    let text = format!("{value:.digits$}");
    let text = match precision {
        None if text.contains('.') => text.trim_end_matches('0').trim_end_matches('.'),
        _ => &text,
    };
    match text.strip_prefix('-') {
        Some(zero) if zero.chars().all(|c| matches!(c, '0' | '.')) => zero.into(),
        _ => text.into(),
    }
}

#[derive(Default)]
struct Extent {
    range: Option<(f64, f64)>,
    missing: usize,
}

impl Extent {
    fn of(values: impl IntoIterator<Item = f64>) -> Self {
        let mut extent = Self::default();
        for value in values {
            if value.is_finite() {
                let (low, high) = extent.range.unwrap_or((value, value));
                extent.range = Some((low.min(value), high.max(value)));
            } else {
                extent.missing += 1;
            }
        }
        extent
    }
}

fn push_missing(out: &mut String, missing: usize) {
    if missing > 0 {
        let _ = write!(out, ", {missing} missing");
    }
}

fn push_rest(parts: &mut Vec<String>, total: usize, what: &str) {
    if total > LISTED {
        parts.push(format!("{} more {what}", total - LISTED));
    }
}

fn chart_summary(chart: &ChartNode) -> String {
    let mut parts = Vec::new();
    let output = &chart.output;
    for (name, axis) in [("X", &chart.x_axis), ("Y", &chart.y_axis)] {
        if !axis.show {
            continue;
        }
        let ends = match &axis.tick_labels[..] {
            [only] => Some(only.to_string()),
            [first, .., last] => Some(format!("{first} to {last}")),
            [] => {
                let bound = |end: Option<f64>| end.filter(|value| value.is_finite());
                bound(axis.min).zip(bound(axis.max)).map(|(min, max)| {
                    let text = |value| number(value, axis.precision);
                    format!("{} to {}", text(min), text(max))
                })
            }
        };
        match (&axis.label, ends) {
            (Some(label), Some(ends)) => parts.push(format!("{name} axis {label}, {ends}")),
            (Some(label), None) => parts.push(format!("{name} axis {label}")),
            (None, Some(ends)) => parts.push(format!("{name} axis {ends}")),
            (None, None) => {}
        }
    }
    if output.sample_count < output.full_count && output.sample_count > 0 {
        parts.push(format!(
            "Samples {} to {} of {}",
            chart.viewport_start + 1,
            chart.viewport_start + output.sample_count,
            output.full_count
        ));
    }
    let text = |value| number(value, chart.y_axis.precision);
    for series in chart.series.iter().take(LISTED) {
        let visible = chart.visible_samples(series);
        let extent = Extent::of(visible.iter().copied());
        let Some((low, high)) = extent.range else {
            parts.push(format!("{}: no data", series.name));
            continue;
        };
        let latest = match visible.last() {
            Some(value) if value.is_finite() => text(*value),
            _ => "missing".into(),
        };
        let mut line = format!(
            "{}: latest {latest}, range {} to {}",
            series.name,
            text(low),
            text(high)
        );
        push_missing(&mut line, extent.missing);
        parts.push(line);
    }
    push_rest(&mut parts, chart.series.len(), "series");
    if chart.series.is_empty() {
        parts.push("No data".into());
    }
    let drawn = || chart.thresholds.iter().filter(|t| t.value.is_finite());
    for threshold in drawn().take(LISTED) {
        let value = text(threshold.value);
        parts.push(match &threshold.label {
            Some(label) => format!("Threshold {label} at {value}"),
            None => format!("Threshold at {value}"),
        });
    }
    push_rest(&mut parts, drawn().count(), "thresholds");
    parts.join(". ")
}

fn sparkline_summary(spark: &SparklineNode) -> String {
    let (count, latest, low, high, missing) = if let Some(samples) = &spark.samples {
        let text = |value| number(value, None);
        (
            samples.count,
            samples.latest.map_or_else(|| "missing".into(), text),
            text(samples.low),
            text(samples.high),
            samples.missing,
        )
    } else if let (Some(latest), Some(low), Some(high)) = (
        spark.data.last(),
        spark.data.iter().min(),
        spark.data.iter().max(),
    ) {
        (
            spark.data.len(),
            latest.to_string(),
            low.to_string(),
            high.to_string(),
            0,
        )
    } else {
        return "No data".into();
    };
    let unit = if count == 1 { "sample" } else { "samples" };
    let mut out = format!("{count} {unit}, latest {latest}, range {low} to {high}");
    push_missing(&mut out, missing);
    out
}

fn heatmap_summary(heatmap: &HeatmapNode) -> String {
    let rows = heatmap.matrix();
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    let cells = || {
        rows.iter().enumerate().flat_map(|(y, row)| {
            row.iter()
                .enumerate()
                .filter(|(_, value)| value.is_finite())
                .map(move |(x, &value)| (y, x, value))
        })
    };
    // Keep the first cell when several share an extreme.
    let lowest = cells().reduce(|best, cell| if cell.2 < best.2 { cell } else { best });
    let highest = cells().reduce(|best, cell| if cell.2 > best.2 { cell } else { best });
    let (Some(lowest), Some(highest)) = (lowest, highest) else {
        return "No data".into();
    };
    let label = |labels: &[Arc<str>], index: usize, what: &str| match labels.get(index) {
        Some(label) if !label.trim().is_empty() => label.to_string(),
        _ => format!("{what} {}", index + 1),
    };
    let cell = |(y, x, value): (usize, usize, f64)| {
        format!(
            "{} at {}, {}",
            number(value, heatmap.precision),
            label(&heatmap.row_labels, y, "row"),
            label(&heatmap.column_labels, x, "column")
        )
    };
    let mut parts = vec![
        format!("{} rows by {columns} columns", rows.len()),
        format!("Highest {}", cell(highest)),
        format!("Lowest {}", cell(lowest)),
    ];
    // Short rows leave the same blank cells as non-finite values.
    let missing = rows
        .len()
        .saturating_mul(columns)
        .saturating_sub(cells().count());
    if missing > 0 {
        parts.push(format!("{missing} missing"));
    }
    parts.join(". ")
}

#[cfg(test)]
mod tests {
    use super::number;

    #[test]
    fn numbers_hide_float_noise_without_losing_small_or_huge_values() {
        for (value, precision, expected) in [
            (0.1 + 0.2, None, "0.3"),
            (-1234.5678, None, "-1234.57"),
            (120.0, None, "120"),
            (-0.0, None, "0"),
            (2.0, Some(2), "2.00"),
            (-0.0001, Some(2), "0.00"),
            (1e-7, Some(2), "0.00"),
            (-0.5, Some(0), "0"),
            (1e300, None, "1.000e300"),
            (0.000_012_5, None, "0.0000125"),
        ] {
            assert_eq!(number(value, precision), expected);
        }
    }
}
