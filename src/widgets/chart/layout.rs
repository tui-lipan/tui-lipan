use crate::widgets::Chart;

pub fn measure_chart(chart: &Chart) -> (u16, u16) {
    let max_points = chart
        .series
        .iter()
        .map(|series| series.data.len())
        .max()
        .unwrap_or(0)
        .max(8);

    let mut w = max_points.min(120) as u16;
    if chart.y_axis.show {
        w = w.saturating_add(chart.y_axis.gutter_width());
    }
    if chart.show_legend {
        w = w.saturating_add(4);
    }

    let mut h = 6u16;
    if chart.x_axis.show {
        h = h.saturating_add(1);
    }
    if chart.show_legend {
        h = h.saturating_add(1);
    }

    for axis in [&chart.x_axis, &chart.y_axis] {
        if axis.show
            && let Some(title) = &axis.label
        {
            w = w.max(
                unicode_width::UnicodeWidthStr::width(title.as_ref()).min(u16::MAX as usize) as u16,
            );
            h = h.saturating_add(1);
        }
    }
    w = w.saturating_add(chart.padding.horizontal());
    h = h.saturating_add(chart.padding.vertical());

    if chart.border {
        w = w.saturating_add(2);
        h = h.saturating_add(2);
    }

    (w, h)
}
